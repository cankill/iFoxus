// JXA adapter for an explicitly started, visible local session.
ObjC.import("Foundation");
function run(args) {
    const browser = Application(args[0]);
    if (!browser.running() || !browser.frontmost() || !browser.windows.length) return "";
    const window = browser.windows[0];
    const tab = args[0] === "com.apple.Safari" ? window.currentTab : window.activeTab;
    const address = tab.url();
    if (!address) return "";
    const parts = $.NSURLComponents.componentsWithString(address);
    if (!parts || !parts.scheme) return "";
    const scheme = ObjC.unwrap(parts.scheme);
    if (scheme === "file") return "Local file";
    if (scheme !== "http" && scheme !== "https" && scheme !== "ftp") return "";
    const host = ObjC.unwrap(parts.host);
    if (!host) return "";
    const port = ObjC.unwrap(parts.port);
    return host.replace(/^www\./, "") + (port == null ? "" : ":" + port);
}
