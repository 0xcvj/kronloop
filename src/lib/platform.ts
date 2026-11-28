/**
 * True when the app runs on Windows. The app has no OS plugin, so this reads
 * the web view's user agent (WebView2 on Windows says "Windows").
 */
export function isWindows(): boolean {
  return typeof navigator !== "undefined" && /windows/i.test(navigator.userAgent);
}
