/** True inside the Zapp Desktop app (Tauri), where requests are sent from Rust and are not limited by CORS. */
export const isDesktop = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export const DESKTOP_DOWNLOAD_URL = "https://github.com/dimsmaul/zapp-desktop/releases";
