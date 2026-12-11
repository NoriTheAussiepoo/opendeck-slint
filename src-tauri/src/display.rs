//! Keeps the images on devices in step with the profiles. Every change to a slot (state, image, title,
//! press, ok / alert flash) queues the slot here; one worker renders queued slots in order and sends the
//! result to the device. The UI shows the same rendered images, so it needs no renderer of its own.

use crate::render::{self, Flags};
use crate::shared::{ActionContext, Context, DEVICES};

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use dashmap::DashMap;
use image::RgbaImage;
use tokio::sync::mpsc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flash {
	Ok,
	Alert,
}

static PRESSED: LazyLock<DashMap<Context, bool>> = LazyLock::new(DashMap::new);
/// Active flashes by instance context, with a generation so that an older timer does not end a newer flash.
static FLASHES: LazyLock<DashMap<ActionContext, (Flash, u64)>> = LazyLock::new(DashMap::new);
static RENDERED: LazyLock<DashMap<Context, Arc<RgbaImage>>> = LazyLock::new(DashMap::new);
static QUEUE: LazyLock<mpsc::UnboundedSender<Context>> = LazyLock::new(|| {
	let (tx, rx) = mpsc::unbounded_channel();
	tokio::spawn(worker(rx));
	tx
});

/// The last image rendered for a slot of a device's selected profile.
pub fn rendered(context: &Context) -> Option<Arc<RgbaImage>> {
	RENDERED.get(context).map(|r| r.clone())
}

/// Pixel size of a slot's image, as the device (and the UI) shows it.
pub fn slot_size(context: &Context) -> (u32, u32) {
	if context.controller == "Infobar" {
		return (248, 58);
	}
	let big = DEVICES.get(&context.device).is_some_and(|d| context.device.starts_with("sd-") && d.rows == 4 && d.columns == 8);
	if big { (192, 192) } else { (144, 144) }
}

/// Queues a slot to be rendered and sent to its device.
pub fn refresh(context: Context) {
	let _ = QUEUE.send(context);
}

/// Queues every slot of a device's selected profile.
pub async fn refresh_device(device: &str) {
	let Some(info) = DEVICES.get(device).map(|d| d.clone()) else { return };
	let Ok(profile) = crate::store::profiles::DEVICE_STORES.write().await.get_selected_profile(device) else {
		return;
	};
	let slot = |controller: &str, position: u8| Context {
		device: device.to_owned(),
		profile: profile.clone(),
		controller: controller.to_owned(),
		position,
	};
	for position in 0..(info.rows * info.columns + info.touchpoints) {
		refresh(slot("Keypad", position));
	}
	for position in 0..info.encoders {
		refresh(slot("Encoder", position));
	}
	for position in 0..info.infobars {
		refresh(slot("Infobar", position));
	}
}

/// Re-renders every connected device, e.g. after the rotation setting changed.
pub async fn refresh_all() {
	let ids: Vec<String> = DEVICES.iter().map(|d| d.key().clone()).collect();
	for id in ids {
		refresh_device(&id).await;
	}
}

pub fn set_pressed(context: Context, pressed: bool) {
	PRESSED.insert(context.clone(), pressed);
	refresh(context);
}

fn flash(context: ActionContext, kind: Flash) {
	static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
	let generation = GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
	FLASHES.insert(context.clone(), (kind, generation));
	refresh((&context).into());
	tokio::spawn(async move {
		tokio::time::sleep(Duration::from_millis(1500)).await;
		if FLASHES.remove_if(&context, |_, (_, g)| *g == generation).is_some() {
			refresh((&context).into());
		}
	});
}

pub fn show_ok(context: ActionContext) {
	flash(context, Flash::Ok);
}

pub fn show_alert(context: ActionContext) {
	flash(context, Flash::Alert);
}

/// Forgets the cached images of a device (disconnect).
pub fn forget_device(device: &str) {
	RENDERED.retain(|k, _| k.device != device);
	PRESSED.retain(|k, _| k.device != device);
}

async fn worker(mut rx: mpsc::UnboundedReceiver<Context>) {
	while let Some(first) = rx.recv().await {
		// Drain whatever else is queued, keeping the first occurrence of each slot.
		let mut batch = vec![first];
		while let Ok(next) = rx.try_recv() {
			batch.push(next);
		}
		let mut seen = HashSet::new();
		batch.retain(|c| seen.insert(c.clone()));

		for context in batch {
			if let Err(error) = render_slot(&context).await {
				log::warn!("Failed to update image of {context:?}: {error}");
			}
		}
	}
}

async fn render_slot(context: &Context) -> Result<(), anyhow::Error> {
	if Some(&context.profile) != crate::store::profiles::DEVICE_STORES.write().await.get_selected_profile(&context.device).ok().as_ref() {
		return Ok(());
	}

	let instance = {
		let locks = crate::store::profiles::acquire_locks().await;
		crate::store::profiles::get_slot(context, &locks).await?.clone()
	};

	let Some(instance) = instance else {
		RENDERED.remove(context);
		crate::ui::emit(crate::ui::UiEvent::SlotImage(context.clone()));
		return crate::events::outbound::devices::update_image(context.clone(), None).await;
	};

	let Some(state) = instance.states.get(instance.current_state as usize).cloned() else {
		return Ok(());
	};
	let fallback = instance
		.action
		.states
		.get(instance.current_state as usize)
		.map(|s| s.image.clone())
		.unwrap_or_else(|| instance.action.icon.clone());
	let flash = FLASHES.get(&instance.context).map(|f| f.0);
	let flags = Flags {
		show_ok: flash == Some(Flash::Ok),
		show_alert: flash == Some(Flash::Alert),
		pressed: PRESSED.get(context).is_some_and(|p| *p),
		rotation: crate::store::get_settings().value.rotation,
	};
	let (width, height) = slot_size(context);

	let image = tokio::task::spawn_blocking(move || render::render_state(&state, Some(&fallback), width, height, flags)).await?;
	let data_url = render::to_device_data_url(&image);
	RENDERED.insert(context.clone(), Arc::new(image));
	crate::ui::emit(crate::ui::UiEvent::SlotImage(context.clone()));
	crate::events::outbound::devices::update_image(context.clone(), Some(data_url)).await
}
