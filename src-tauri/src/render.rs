//! Renders the image shown on a key, encoder or infobar: the state's image, its background colour,
//! the title text, and the ok / alert overlays. This used to happen in the webview's canvas; it lives
//! in the backend so that the device keeps updating while no window exists.

use crate::shared::ActionState;

use std::path::Path;
use std::sync::{Arc, LazyLock};

use base64::Engine as _;
use image::RgbaImage;
use resvg::tiny_skia::{self, FilterQuality, Pixmap, PixmapPaint, Rect, Transform};
use resvg::usvg;

/// Images shipped with the application, referenced by plugins and profiles as `opendeck/<name>`.
const ASSETS: &[(&str, &[u8])] = &[
	("alert.png", include_bytes!("../../static/alert.png")),
	("ok.png", include_bytes!("../../static/ok.png")),
	("cube.png", include_bytes!("../../static/cube.png")),
	("multi-action.png", include_bytes!("../../static/multi-action.png")),
	("toggle-action.png", include_bytes!("../../static/toggle-action.png")),
];

pub fn asset(name: &str) -> Option<&'static [u8]> {
	ASSETS.iter().find(|(n, _)| *n == name).map(|(_, bytes)| *bytes)
}

/// The fonts for titles: the bundled families (Liberation Sans is the default) and the system's.
static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
	let mut db = usvg::fontdb::Database::new();
	if let Some(dir) = bundled_fonts_dir() {
		db.load_fonts_dir(dir);
	}
	db.load_system_fonts();
	db.set_sans_serif_family("Liberation Sans");
	Arc::new(db)
});

fn bundled_fonts_dir() -> Option<std::path::PathBuf> {
	let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
	// Installed layout first, then the source tree (for `cargo run`).
	let mut candidates = vec![exe_dir.join("fonts")];
	#[cfg(target_os = "linux")]
	candidates.push(std::path::PathBuf::from("/usr/lib/OpenDeck/fonts"));
	candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../static/fonts"));
	candidates.into_iter().find(|p| p.is_dir())
}

/// The font families available for titles, sorted and deduplicated.
pub fn font_families() -> Vec<String> {
	let mut families: Vec<String> = FONTS.faces().filter_map(|face| face.families.first().map(|(name, _)| name.clone())).collect();
	families.sort_unstable_by_key(|f| f.to_lowercase());
	families.dedup();
	families
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Flags {
	pub show_ok: bool,
	pub show_alert: bool,
	pub pressed: bool,
	/// Clockwise rotation in degrees, from the application settings.
	pub rotation: u16,
}

enum Source {
	Raster(Pixmap),
	Svg(Box<usvg::Tree>),
}

impl Source {
	fn size(&self) -> (f32, f32) {
		match self {
			Source::Raster(p) => (p.width() as f32, p.height() as f32),
			Source::Svg(t) => (t.size().width(), t.size().height()),
		}
	}

	/// Draws the source stretched over `rect` (the canvas `drawImage` behaviour).
	fn draw(&self, target: &mut Pixmap, rect: Rect) {
		let (w, h) = self.size();
		if w <= 0.0 || h <= 0.0 {
			return;
		}
		let transform = Transform::from_row(rect.width() / w, 0.0, 0.0, rect.height() / h, rect.x(), rect.y());
		match self {
			Source::Raster(p) => {
				let paint = PixmapPaint {
					quality: FilterQuality::Bicubic,
					..Default::default()
				};
				// tiny-skia samples without mipmaps, so shrinking a large image (plugins often send 288 px
				// or more) aliases. Shrink it with a proper filter first, then draw it at 1:1.
				let (tw, th) = (rect.width().round() as u32, rect.height().round() as u32);
				if (tw as f32) < w * 0.9
					&& tw > 0
					&& th > 0
					&& let Some(small) = downscale(p, tw, th)
				{
					let at = Transform::from_translate(rect.x().round(), rect.y().round());
					target.draw_pixmap(0, 0, small.as_ref(), &paint, at, None);
				} else {
					target.draw_pixmap(0, 0, p.as_ref(), &paint, transform, None);
				}
			}
			Source::Svg(tree) => resvg::render(tree, transform, &mut target.as_mut()),
		}
	}
}

/// Resizes a premultiplied pixmap with Lanczos3 (filtering premultiplied data keeps edges free of dark fringes).
fn downscale(pixmap: &Pixmap, width: u32, height: u32) -> Option<Pixmap> {
	let source = RgbaImage::from_raw(pixmap.width(), pixmap.height(), pixmap.data().to_vec())?;
	let mut data = image::imageops::resize(&source, width, height, image::imageops::FilterType::Lanczos3).into_raw();
	// Lanczos rings; keep every channel within alpha so the data stays valid premultiplied colour.
	for px in data.as_chunks_mut::<4>().0 {
		let a = px[3];
		px[0] = px[0].min(a);
		px[1] = px[1].min(a);
		px[2] = px[2].min(a);
	}
	Pixmap::from_vec(data, tiny_skia::IntSize::from_wh(width, height)?)
}

fn svg_options() -> usvg::Options<'static> {
	usvg::Options {
		font_family: "Liberation Sans".to_owned(),
		fontdb: FONTS.clone(),
		..Default::default()
	}
}

fn parse_svg(data: &[u8], resources_dir: Option<&Path>) -> Option<Source> {
	let mut options = svg_options();
	options.resources_dir = resources_dir.map(Path::to_path_buf);
	usvg::Tree::from_data(data, &options).ok().map(|t| Source::Svg(Box::new(t)))
}

fn raster_to_pixmap(image: RgbaImage) -> Option<Pixmap> {
	let (w, h) = image.dimensions();
	let mut data = image.into_raw();
	for px in data.as_chunks_mut::<4>().0 {
		let a = px[3] as u16;
		px[0] = ((px[0] as u16 * a + 127) / 255) as u8;
		px[1] = ((px[1] as u16 * a + 127) / 255) as u8;
		px[2] = ((px[2] as u16 * a + 127) / 255) as u8;
	}
	Pixmap::from_vec(data, tiny_skia::IntSize::from_wh(w, h)?)
}

fn looks_like_svg(bytes: &[u8]) -> bool {
	let head = &bytes[..bytes.len().min(512)];
	let head = String::from_utf8_lossy(head);
	let head = head.trim_start_matches('\u{feff}').trim_start();
	head.starts_with("<svg") || head.starts_with("<?xml") || head.starts_with("<!--") || head.starts_with("<!DOCTYPE svg") || bytes.starts_with(&[0x1f, 0x8b])
}

fn decode_bytes(bytes: &[u8], resources_dir: Option<&Path>) -> Option<Source> {
	if looks_like_svg(bytes) {
		return parse_svg(bytes, resources_dir);
	}
	let image = image::load_from_memory(bytes).ok()?.to_rgba8();
	raster_to_pixmap(image).map(Source::Raster)
}

/// Whether a path on disk may be read for an image: inside the config directory, unless developer mode is on
/// (the same rule as the plugin webserver).
fn path_allowed(path: &Path) -> bool {
	if crate::store::get_settings().value.developer {
		return true;
	}
	let Ok(config) = crate::shared::config_dir().canonicalize() else { return false };
	path.canonicalize().is_ok_and(|p| p.starts_with(config))
}

/// Loads an image reference as stored in an action state: a data URL, an `opendeck/` asset, or a path.
fn load(image: &str) -> Option<Source> {
	if let Some(name) = image.strip_prefix("opendeck/") {
		return decode_bytes(asset(name)?, None);
	}

	if let Some(rest) = image.strip_prefix("data:") {
		let (meta, data) = rest.split_once(',')?;
		if meta.ends_with(";base64") {
			let data = data.trim().trim_end_matches(';');
			let bytes = base64::engine::general_purpose::STANDARD
				.decode(data)
				.or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(data.trim_end_matches('=')))
				.ok()?;
			if bytes.is_empty() {
				return None;
			}
			return decode_bytes(&bytes, None);
		}
		let data = data.trim_end_matches(';');
		let decoded = urlencoding::decode(data).map(|c| c.into_owned()).unwrap_or_else(|_| data.to_owned());
		return parse_svg(decoded.as_bytes(), None);
	}

	let path = Path::new(image);
	if !path.is_absolute() || !path_allowed(path) {
		return None;
	}
	let bytes = std::fs::read(path).ok()?;
	decode_bytes(&bytes, path.parent())
}

/// Loads `image`, or `fallback` when `image` is empty. `None` means the alert image should be shown.
fn load_with_fallback(image: &str, fallback: Option<&str>) -> Option<Source> {
	if image.is_empty() {
		return fallback.filter(|f| !f.is_empty()).and_then(load);
	}
	load(image)
}

fn parse_colour(value: &str) -> Option<tiny_skia::Color> {
	let hex = value.trim().strip_prefix('#')?;
	let digit = |i: usize, n: usize| u8::from_str_radix(&hex[i..i + n], 16).ok();
	let (r, g, b, a) = match hex.len() {
		3 => (digit(0, 1)? * 17, digit(1, 1)? * 17, digit(2, 1)? * 17, 255),
		4 => (digit(0, 1)? * 17, digit(1, 1)? * 17, digit(2, 1)? * 17, digit(3, 1)? * 17),
		6 => (digit(0, 2)?, digit(2, 2)?, digit(4, 2)?, 255),
		8 => (digit(0, 2)?, digit(2, 2)?, digit(4, 2)?, digit(6, 2)?),
		_ => return None,
	};
	Some(tiny_skia::Color::from_rgba8(r, g, b, a))
}

/// Parses a hex colour into straight RGBA components.
pub fn parse_colour_rgba(value: &str) -> Option<(u8, u8, u8, u8)> {
	let c = parse_colour(value)?.to_color_u8();
	Some((c.red(), c.green(), c.blue(), c.alpha()))
}

fn xml_escape(text: &str) -> String {
	let mut out = String::with_capacity(text.len());
	for c in text.chars() {
		match c {
			'&' => out.push_str("&amp;"),
			'<' => out.push_str("&lt;"),
			'>' => out.push_str("&gt;"),
			'"' => out.push_str("&quot;"),
			'\'' => out.push_str("&apos;"),
			c if (c as u32) < 0x20 && c != '\t' => {}
			c => out.push(c),
		}
	}
	out
}

/// Draws the title the way the old canvas code did: centred, stroke under fill, `size * 2` pixels at 144 px.
fn draw_title(target: &mut Pixmap, state: &ActionState) {
	let text = state.text_override.as_deref().filter(|t| !t.is_empty()).unwrap_or(&state.text);
	if text.is_empty() {
		return;
	}
	let (w, h) = (target.width() as f32, target.height() as f32);
	let scale = h / 144.0;
	let size = state.size.0 as f32 * 2.0 * scale;
	// A canvas ignores a line width of 0 and keeps its default of 1.
	let line_width = match state.stroke_size.0 as f32 * scale {
		v if v > 0.0 => v,
		_ => 1.0,
	};
	let lines: Vec<&str> = text.split('\n').collect();
	let y0 = match state.alignment.as_str() {
		"top" => line_width,
		"bottom" => h - size * lines.len() as f32 - line_width,
		_ => h / 2.0 - size * lines.len() as f32 * 0.5,
	};

	let weight = if state.style.contains("Bold") { "bold" } else { "normal" };
	let style = if state.style.contains("Italic") { "italic" } else { "normal" };
	let family = xml_escape(&state.family);
	let fill = xml_escape(&state.colour);
	let stroke = xml_escape(&state.stroke_colour);

	let mut svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">"#);
	for (i, line) in lines.iter().enumerate() {
		let y = y0 + size * i as f32;
		svg += &format!(
			r#"<text id="l{i}" x="{x}" y="{y}" font-family="'{family}', sans-serif" font-size="{size}" font-weight="{weight}" font-style="{style}" text-anchor="middle" dominant-baseline="text-before-edge" fill="{fill}" stroke="{stroke}" stroke-width="{line_width}" paint-order="stroke" xml:space="preserve">{text}</text>"#,
			x = w / 2.0,
			text = xml_escape(line),
		);
	}
	svg += "</svg>";

	let Ok(tree) = usvg::Tree::from_str(&svg, &svg_options()) else { return };
	resvg::render(&tree, Transform::identity(), &mut target.as_mut());

	if state.underline {
		let black = tiny_skia::Paint {
			shader: tiny_skia::Shader::SolidColor(tiny_skia::Color::BLACK),
			..Default::default()
		};
		let colour = tiny_skia::Paint {
			shader: tiny_skia::Shader::SolidColor(parse_colour(&state.colour).unwrap_or(tiny_skia::Color::WHITE)),
			..Default::default()
		};
		for i in 0..lines.len() {
			let Some(bbox) = tree.node_by_id(&format!("l{i}")).map(|n| n.abs_bounding_box()) else {
				continue;
			};
			let width = bbox.width();
			let x = w / 2.0;
			let y = y0 + size * i as f32 + size;
			if let Some(r) = Rect::from_xywh(x - width / 2.0 - 3.0, y, width + 6.0, 9.0) {
				target.fill_rect(r, &black, Transform::identity(), None);
			}
			if let Some(r) = Rect::from_xywh(x - width / 2.0, y + 4.0, width, 3.0) {
				target.fill_rect(r, &colour, Transform::identity(), None);
			}
		}
	}
}

fn draw_overlay(target: &mut Pixmap, name: &str) {
	if let Some(source) = asset(name).and_then(|b| decode_bytes(b, None)) {
		let rect = Rect::from_xywh(0.0, 0.0, target.width() as f32, target.height() as f32).unwrap();
		source.draw(target, rect);
	}
}

/// Renders one state into a `width` x `height` image (straight, not premultiplied, alpha).
pub fn render_state(state: &ActionState, fallback: Option<&str>, width: u32, height: u32, flags: Flags) -> RgbaImage {
	let Some(mut canvas) = Pixmap::new(width.max(1), height.max(1)) else {
		return RgbaImage::new(width, height);
	};
	let (w, h) = (canvas.width() as f32, canvas.height() as f32);
	let mut show_alert = flags.show_alert;

	let image = state.image_override.as_deref().unwrap_or(&state.image);
	match load_with_fallback(image, fallback) {
		Some(source) => {
			if !state.background_colour.starts_with("#000000")
				&& let Some(colour) = parse_colour(&state.background_colour)
			{
				canvas.fill(colour);
			}
			let image_scale = state.image_scale.max(10) as f32 / 100.0;
			let (sw, sh) = (w * image_scale, h * image_scale);
			if let Some(rect) = Rect::from_xywh((w - sw) / 2.0, (h - sh) / 2.0, sw, sh) {
				source.draw(&mut canvas, rect);
			}
		}
		None => show_alert = true,
	}

	if state.show {
		draw_title(&mut canvas, state);
	}

	if flags.show_ok {
		draw_overlay(&mut canvas, "ok.png");
	}
	if show_alert {
		draw_overlay(&mut canvas, "alert.png");
	}

	if flags.pressed {
		let margin = 0.1;
		if let Some(mut small) = Pixmap::new(canvas.width(), canvas.height()) {
			let transform = Transform::from_row(1.0 - margin * 2.0, 0.0, 0.0, 1.0 - margin * 2.0, w * margin, h * margin);
			small.draw_pixmap(0, 0, canvas.as_ref(), &PixmapPaint::default(), transform, None);
			canvas = small;
		}
	}

	if !flags.rotation.is_multiple_of(360)
		&& let Some(mut rotated) = Pixmap::new(canvas.width(), canvas.height())
	{
		let transform = Transform::from_rotate_at(flags.rotation as f32, w / 2.0, h / 2.0);
		rotated.draw_pixmap(0, 0, canvas.as_ref(), &PixmapPaint::default(), transform, None);
		canvas = rotated;
	}

	pixmap_to_rgba(canvas)
}

fn pixmap_to_rgba(pixmap: Pixmap) -> RgbaImage {
	let (w, h) = (pixmap.width(), pixmap.height());
	let mut data = pixmap.take();
	for px in data.as_chunks_mut::<4>().0 {
		let a = px[3] as u16;
		if a != 0 && a != 255 {
			px[0] = ((px[0] as u16 * 255 + a / 2) / a).min(255) as u8;
			px[1] = ((px[1] as u16 * 255 + a / 2) / a).min(255) as u8;
			px[2] = ((px[2] as u16 * 255 + a / 2) / a).min(255) as u8;
		}
	}
	RgbaImage::from_raw(w, h, data).unwrap_or_else(|| RgbaImage::new(w, h))
}

/// Encodes a rendered image for the device as a lossless PNG data URL, composited onto black (keys have no
/// transparency). The device code does the one lossy encode, at the key's native size; encoding JPEG here
/// as well compressed every image twice.
pub fn to_device_data_url(image: &RgbaImage) -> String {
	let rgb = image::RgbImage::from_fn(image.width(), image.height(), |x, y| {
		let [r, g, b, a] = image.get_pixel(x, y).0;
		let over_black = |c: u8| ((c as u16 * a as u16 + 127) / 255) as u8;
		image::Rgb([over_black(r), over_black(g), over_black(b)])
	});
	let mut buf = std::io::Cursor::new(Vec::new());
	let _ = rgb.write_to(&mut buf, image::ImageFormat::Png);
	format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(buf.get_ref()))
}

/// Resizes an image a user picked to 288x288, keeping its aspect ratio, as a PNG data URL.
pub fn resize_to_data_url(bytes: &[u8]) -> Option<String> {
	let source = decode_bytes(bytes, None)?;
	let mut canvas = Pixmap::new(288, 288)?;
	let (w, h) = source.size();
	let (mut x, mut y, mut sw, mut sh) = (0.0, 0.0, 288.0, 288.0);
	if w > h {
		sh = 288.0 * h / w;
		y = (288.0 - sh) / 2.0;
	} else if w < h {
		sw = 288.0 * w / h;
		x = (288.0 - sw) / 2.0;
	}
	source.draw(&mut canvas, Rect::from_xywh(x, y, sw, sh)?);
	let png = canvas.encode_png().ok()?;
	Some(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png)))
}

#[cfg(test)]
mod tests {
	use super::*;

	fn state() -> ActionState {
		ActionState {
			image: "opendeck/multi-action.png".to_owned(),
			text: "Hi".to_owned(),
			..Default::default()
		}
	}

	#[test]
	fn renders_asset_with_title() {
		let img = render_state(&state(), None, 144, 144, Flags::default());
		assert_eq!(img.dimensions(), (144, 144));
		assert!(img.pixels().any(|p| p[3] != 0));
	}

	#[test]
	fn missing_image_shows_alert() {
		let mut s = state();
		s.image = "data:image/png;base64,".to_owned();
		s.show = false;
		let img = render_state(&s, None, 144, 144, Flags::default());
		let alert = render_state(
			&ActionState {
				image: "opendeck/alert.png".to_owned(),
				show: false,
				..Default::default()
			},
			None,
			144,
			144,
			Flags::default(),
		);
		assert_eq!(img.as_raw(), alert.as_raw());
	}

	#[test]
	fn svg_data_url() {
		let s = ActionState {
			image: "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='10' height='10'%3E%3Crect width='10' height='10' fill='red'/%3E%3C/svg%3E".to_owned(),
			show: false,
			..Default::default()
		};
		let img = render_state(&s, None, 144, 144, Flags::default());
		assert_eq!(img.get_pixel(72, 72).0, [255, 0, 0, 255]);
	}

	#[test]
	fn colours() {
		assert!(parse_colour("#fff").is_some());
		assert!(parse_colour("#11223344").is_some());
		assert!(parse_colour("red").is_none());
	}
}
