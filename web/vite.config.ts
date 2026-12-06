import { defineConfig, type Plugin } from "vite";
import solid from "vite-plugin-solid";
import { contentSecurityPolicy } from "./src/lib/csp";

function cspPlugin(secure: boolean): Plugin {
    return {
        name: "toloo-csp",
        apply: "build",
        transformIndexHtml(html) {
            return {
                html,
                tags: [
                    {
                        tag: "meta",
                        attrs: {
                            "http-equiv": "Content-Security-Policy",
                            content: contentSecurityPolicy(secure),
                        },
                        injectTo: "head-prepend",
                    },
                ],
            };
        },
    };
}

const secureCsp = process.env.TOLOO_WEB_CSP_INSECURE !== "1";
const galleryOnly = process.env.TOLOO_GALLERY === "1";

export default defineConfig({
    plugins: [solid(), cspPlugin(secureCsp)],
    server: {
        port: 5173,
        fs: { allow: [".."] },
    },
    build: {
        target: "es2022",
        rollupOptions: galleryOnly
            ? { input: { gallery: "gallery.html" } }
            : undefined,
    },
});
