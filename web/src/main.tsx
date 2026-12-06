import { render } from "solid-js/web";
import App from "./App";
import { registerServiceWorker } from "./lib/pwa";
import { initWasm } from "./lib/wasm";
import { applyPreferences } from "./lib/prefs";
import "./styles.css";

const root = document.getElementById("root");
if (!root) throw new Error("missing #root");

try {
    applyPreferences();
    await initWasm();
    render(() => <App />, root);
    registerServiceWorker();
} catch (error) {
    root.innerHTML = "";
    const message = document.createElement("pre");
    message.className = "boot-failure";
    message.textContent = `Toloo failed to start.\n\n${
        error instanceof Error ? error.message : String(error)
    }`;
    root.appendChild(message);
}
