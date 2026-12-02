import { describe, expect, it } from "vitest";
import { contentSecurityPolicy } from "./csp";

function directive(policy: string, name: string): string | undefined {
    return policy
        .split("; ")
        .find((entry) => entry.startsWith(`${name} `));
}

describe("web content security policy", () => {
    it("pairs secure pages with https and wss relays", () => {
        const policy = contentSecurityPolicy(true);
        expect(directive(policy, "connect-src")).toBe(
            "connect-src 'self' https: wss:",
        );
        expect(directive(policy, "connect-src")).not.toContain(" http:");
        expect(directive(policy, "connect-src")).not.toContain(" ws:");
    });

    it("pairs insecure builds with http and ws relays", () => {
        const policy = contentSecurityPolicy(false);
        expect(directive(policy, "connect-src")).toBe(
            "connect-src 'self' http: ws:",
        );
        expect(directive(policy, "connect-src")).not.toContain(" https:");
        expect(directive(policy, "connect-src")).not.toContain(" wss:");
    });

    it("allows wasm and keeps the rest of the surface locked down", () => {
        const policy = contentSecurityPolicy(true);
        expect(directive(policy, "script-src")).toContain(
            "'wasm-unsafe-eval'",
        );
        expect(directive(policy, "worker-src")).toBe("worker-src 'self'");
        expect(directive(policy, "object-src")).toBe("object-src 'none'");
        expect(directive(policy, "base-uri")).toBe("base-uri 'self'");
        expect(directive(policy, "form-action")).toBe(
            "form-action 'self'",
        );
        expect(policy).not.toContain("*");
    });
});
