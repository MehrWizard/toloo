import { Show, createSignal, type JSX } from "solid-js";
import type { Attachment } from "../lib/client";
import { formatBytes } from "../lib/ui";
import { FileIcon } from "./Icons";

export function AttachmentCard(props: {
    attachment: Attachment;
    onDownload: () => Promise<void>;
    onError: (error: unknown) => void;
}): JSX.Element {
    const [busy, setBusy] = createSignal(false);

    async function download(): Promise<void> {
        if (busy()) return;
        setBusy(true);
        try {
            await props.onDownload();
        } catch (error) {
            props.onError(error);
        } finally {
            setBusy(false);
        }
    }

    return (
        <button
            type="button"
            class="attachment-card"
            title={`Save ${props.attachment.name}`}
            onClick={() => void download()}
        >
            <FileIcon size={20} />
            <span class="attachment-main">
                <span class="attachment-name">{props.attachment.name}</span>
                <span class="attachment-meta">
                    {formatBytes(props.attachment.size)} · {props.attachment.mime}
                </span>
            </span>
            <span class="attachment-save">
                <Show when={!busy()} fallback="…">
                    Save
                </Show>
            </span>
        </button>
    );
}
