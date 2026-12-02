export function registerServiceWorker(): void {
    if (!import.meta.env.PROD || !("serviceWorker" in navigator)) return;

    const register = () => {
        const base = import.meta.env.BASE_URL;
        navigator.serviceWorker
            .register(`${base}sw.js`, { scope: base })
            .catch((error) => {
                console.warn("Toloo service worker registration failed:", error);
            });
    };

    if (document.readyState === "complete") {
        register();
    } else {
        window.addEventListener("load", register, { once: true });
    }
}
