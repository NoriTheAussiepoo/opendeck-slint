// Injected into every page the helper shows (HTML plugins and property inspectors), before the page's own
// scripts. It provides what those pages expect from a browser that OpenDeck's standalone window lacks.
(() => {
	// Windows injects initialisation scripts into frames too; only the top-level page needs them.
	if (window !== window.top) return;

	const ipc = (message) => window.ipc.postMessage(JSON.stringify(message));
	const openExternally = (url) => ipc({ kind: "openUrl", url });

	// Popups (e.g. a plugin's setup or login page) are shown over the page in a frame, so that window.opener
	// keeps working. Pages on other sites, and anything opened in a named window, go to the browser.
	let container = null;
	const closePopup = () => {
		if (!container) return;
		container.replaceChildren();
		container.style.display = "none";
	};
	window.open = (url, target) => {
		const absolute = new URL(url ? String(url) : "about:blank", location.href);
		const named = target && target !== "_self" && target !== "_top";
		if (absolute.origin !== location.origin || named) {
			if (/^https?:$/.test(absolute.protocol)) openExternally(absolute.href);
			return null;
		}
		if (!container) {
			container = document.createElement("div");
			container.style.cssText = "position: fixed; inset: 0; z-index: 2147483647; display: none; background: #1e1e1e;";
			document.documentElement.appendChild(container);
		}
		const frame = document.createElement("iframe");
		frame.style.cssText = "border: 0; width: 100%; height: 100%;";
		// The webserver serves this variant with `window.opener` set before the page's scripts run.
		absolute.pathname += "|opendeck_property_inspector_child";
		frame.src = absolute.href;
		frame.onload = () => {
			try {
				const child = frame.contentWindow;
				child.opener = window;
				child.close = closePopup;
				child.fetch = window.fetch;
				child.open = window.open;
			} catch (e) {
				console.warn("OpenDeck: could not prepare popup", e);
			}
		};
		container.replaceChildren(frame);
		container.style.display = "block";
		return frame.contentWindow;
	};

	// Requests to other sites go through the helper, which isn't bound by CORS (plugins call APIs that don't
	// allow browser origins). Requests to OpenDeck's own webserver use the browser as usual.
	const nativeFetch = window.fetch.bind(window);
	const pending = new Map();
	let nextId = 0;

	const toBase64 = (bytes) => {
		let binary = "";
		for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
		return btoa(binary);
	};
	const fromBase64 = (text) => Uint8Array.from(atob(text), (c) => c.charCodeAt(0));

	window.__opendeckFetchResult = (id, result) => {
		const request = pending.get(id);
		if (!request) return;
		pending.delete(id);
		if (result.error) {
			request.reject(new TypeError(result.error));
			return;
		}
		const nullBody = [204, 205, 304].includes(result.status);
		const status = result.status >= 200 && result.status <= 599 ? result.status : 500;
		const response = new Response(nullBody ? null : fromBase64(result.body), { status, statusText: result.statusText, headers: result.headers });
		Object.defineProperty(response, "url", { value: result.url });
		request.resolve(response);
	};

	window.fetch = async (input, init) => {
		const request = new Request(input, init);
		const url = new URL(request.url);
		if (url.origin === location.origin || !/^https?:$/.test(url.protocol)) return nativeFetch(input, init);
		const body = ["GET", "HEAD"].includes(request.method) ? "" : toBase64(new Uint8Array(await request.arrayBuffer()));
		const id = ++nextId;
		return new Promise((resolve, reject) => {
			pending.set(id, { resolve, reject });
			ipc({ kind: "fetch", id, url: request.url, method: request.method, headers: [...request.headers], body });
		});
	};
})();
