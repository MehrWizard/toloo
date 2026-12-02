import { Show, type JSX } from "solid-js";
import type { TolooClient } from "../lib/client";

export function TransferBanner(props: { client: TolooClient }): JSX.Element {
    const progress = () => {
        const transfer = props.client.transfer();
        return transfer.total > 0
            ? Math.min(1, transfer.done / transfer.total)
            : 0;
    };

    return (
        <Show when={props.client.transfer().active}>
            <div class="transfer-banner" role="status">
                <div class="transfer-copy">
                    <span>{props.client.transfer().label}</span>
                    <div class="transfer-track">
                        <div
                            class="transfer-fill"
                            style={{ width: `${progress() * 100}%` }}
                        />
                    </div>
                </div>
                <button
                    type="button"
                    class="ghost-button transfer-cancel"
                    onClick={() => props.client.cancelTransfer()}
                >
                    Cancel
                </button>
            </div>
        </Show>
    );
}
