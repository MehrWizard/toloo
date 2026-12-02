import { createSignal, type JSX } from "solid-js";
import { FileIcon } from "./Icons";

export function AttachButton(props: {
    onFile: (file: File) => Promise<void>;
    onError: (error: unknown) => void;
    disabled?: boolean;
}): JSX.Element {
    const [busy, setBusy] = createSignal(false);
    let input: HTMLInputElement | undefined;

    async function picked(event: Event): Promise<void> {
        const target = event.currentTarget as HTMLInputElement;
        const file = target.files?.[0];
        target.value = "";
        if (!file) return;
        setBusy(true);
        try {
            await props.onFile(file);
        } catch (error) {
            props.onError(error);
        } finally {
            setBusy(false);
        }
    }

    return (
        <>
            <button
                type="button"
                class="icon-button composer-attach"
                aria-label="Attach file"
                title="Attach file"
                disabled={props.disabled || busy()}
                onClick={() => input?.click()}
            >
                <FileIcon />
            </button>
            <input
                ref={input}
                type="file"
                class="attachment-input"
                onChange={(event) => void picked(event)}
            />
        </>
    );
}
