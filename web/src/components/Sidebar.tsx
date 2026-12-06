import { For, Show, createMemo, createSignal, type JSX } from "solid-js";
import type { TolooClient } from "../lib/client";
import type { RoomRecord } from "../lib/db";
import { copyText, formatTimeShort, shortKey } from "../lib/ui";
import { SIDEBAR_TABS } from "../generated/design";
import { Avatar } from "./Avatar";
import {
    DropdownMenu,
    menuPosition,
    menuPositionAbove,
    type DropdownEntry,
} from "./Dropdown";
import {
    CopyIcon,
    EditIcon,
    ExportIcon,
    InboxIcon,
    LogoutIcon,
    MoreIcon,
    PlusIcon,
    ShareIcon,
    AppsIcon,
    SignalIcon,
    SyncIcon,
    TrashIcon,
    UserIcon,
} from "./Icons";

type InboxRow =
    | {
          kind: "room";
          key: string;
          name: string;
          preview: string;
          ts: number;
          unread: number;
          room: RoomRecord;
      }
    | {
          kind: "dm";
          key: string;
          name: string;
          preview: string;
          ts: number;
          unread: number;
          peer: string;
      };

export function Sidebar(props: {
    client: TolooClient;
    onNewRoom: () => void;
    onJoinRoom: () => void;
    onImportRoom: () => void;
    onNewDm: () => void;
    onSettings: () => void;
    onRenameRoom: (room: RoomRecord) => void;
    onShareRoom: (room: RoomRecord) => void;
    onOpenChat: () => void;
}): JSX.Element {
    const identity = () => props.client.identity();
    const [query, setQuery] = createSignal("");
    const [tab, setTab] = createSignal<(typeof SIDEBAR_TABS)[number]["id"]>(
        SIDEBAR_TABS[0].id,
    );
    const [menu, setMenu] = createSignal<{
        room: RoomRecord;
        x: number;
        y: number;
    } | null>(null);
    const [composeMenu, setComposeMenu] = createSignal<{
        x: number;
        y: number;
    } | null>(null);

    const inbox = createMemo<InboxRow[]>(() => {
        const rows: InboxRow[] = props.client.rooms().map((room): InboxRow => {
            const summary = props.client.roomSummaries()[room.pub];
            return {
                kind: "room",
                key: `room:${room.pub}`,
                name: room.name,
                preview: summary?.preview ?? "",
                ts: summary?.ts ?? 0,
                unread: summary?.unread ?? 0,
                room,
            };
        });
        for (const dm of props.client.dmConversations()) {
            rows.push({
                kind: "dm",
                key: `dm:${dm.sigPub}`,
                name: dm.name,
                preview: dm.preview || (dm.ts ? "" : "No messages yet"),
                ts: dm.ts,
                unread: dm.unread,
                peer: dm.sigPub,
            });
        }
        const needle = query().trim().toLowerCase();
        return rows
            .filter(
                (row) =>
                    !needle ||
                    row.name.toLowerCase().includes(needle) ||
                    row.key.toLowerCase().includes(needle),
            )
            .sort(
                (a, b) =>
                    b.ts - a.ts || a.name.localeCompare(b.name),
            );
    });

    function networkLabel(): string {
        const count = props.client.relays().length;
        if (count === 0) return "No relays";
        return count === 1 ? "1 relay" : `${count} relays`;
    }

    function latencyLabel(): string {
        const ms = props.client.relayLatency();
        return ms === null ? "—ms" : `${ms}ms`;
    }

    function latencyTone(): "unknown" | "good" | "warn" | "bad" {
        const ms = props.client.relayLatency();
        if (ms === null) return "unknown";
        if (ms <= 150) return "good";
        if (ms <= 400) return "warn";
        return "bad";
    }

    function isActive(row: InboxRow): boolean {
        if (row.kind === "dm") return props.client.activeDm() === row.peer;
        return (
            !props.client.activeDm() &&
            props.client.activePub() === row.room.pub
        );
    }

    function openRow(row: InboxRow): void {
        if (row.kind === "dm") {
            void props.client
                .selectDm(row.peer)
                .then(() => props.onOpenChat());
            return;
        }
        void props.client.selectRoom(row.room.pub).then(() => props.onOpenChat());
    }

    async function copyRoomKey(room: RoomRecord): Promise<void> {
        try {
            await copyText(room.pub);
            props.client.notify("Room key copied.", "success");
        } catch {
            props.client.notify("Could not copy the room key.", "error");
        }
    }

    async function leaveRoom(room: RoomRecord): Promise<void> {
        if (
            !window.confirm(
                "Leave this room? It is removed from this browser; copies on relays are kept.",
            )
        ) {
            return;
        }
        await props.client.leaveRoom(room.pub);
    }

    async function removeRoom(room: RoomRecord): Promise<void> {
        if (
            !window.confirm(
                "Remove this room from this browser? Relay copies are kept.",
            )
        ) {
            return;
        }
        await props.client.removeRoom(room.pub);
    }

    function entries(room: RoomRecord): DropdownEntry[] {
        return [
            {
                label: "Rename room",
                icon: <EditIcon />,
                disabled: !room.roomIdentity,
                onSelect: () => props.onRenameRoom(room),
            },
            {
                label: "Sync now",
                icon: <SyncIcon />,
                onSelect: () => void props.client.syncRoom(room.pub),
            },
            {
                label: "Share invite",
                icon: <ShareIcon />,
                onSelect: () => props.onShareRoom(room),
            },
            {
                label: "Export messages",
                icon: <ExportIcon />,
                onSelect: () => void props.client.exportRoomMessages(room.pub),
            },
            {
                label: "Copy room key",
                icon: <CopyIcon />,
                onSelect: () => void copyRoomKey(room),
            },
            { separator: true },
            {
                label: "Leave room",
                icon: <LogoutIcon />,
                warn: true,
                onSelect: () => void leaveRoom(room),
            },
            {
                label: "Remove from this device",
                icon: <TrashIcon />,
                danger: true,
                onSelect: () => void removeRoom(room),
            },
        ];
    }

    const composeEntries: DropdownEntry[] = [
        {
            label: "New message",
            icon: <UserIcon />,
            onSelect: () => props.onNewDm(),
        },
        {
            label: "New room",
            icon: <PlusIcon />,
            onSelect: () => props.onNewRoom(),
        },
        {
            label: "Join room",
            icon: <InboxIcon />,
            onSelect: () => props.onJoinRoom(),
        },
        {
            label: "Import room key",
            icon: <ExportIcon />,
            onSelect: () => props.onImportRoom(),
        },
    ];

    return (
        <aside class="sidebar">
            <header class="sidebar-head">
                <button
                    type="button"
                    class="identity-button"
                    aria-label="Identity and settings"
                    onClick={props.onSettings}
                >
                    <Avatar
                        publicKey={identity()?.sigPub ?? ""}
                        size={36}
                        label="This device"
                    />
                    <span class="sidebar-identity">
                        <span class="sidebar-identity-name">
                            {identity()
                                ? shortKey(identity()!.sigPub, 8)
                                : "No identity"}
                        </span>
                        <span class="sidebar-identity-network">
                            {networkLabel()}
                        </span>
                    </span>
                </button>
                <span class="sidebar-spacer" />
                <button
                    type="button"
                    class="latency-button"
                    classList={{
                        good: latencyTone() === "good",
                        warn: latencyTone() === "warn",
                        bad: latencyTone() === "bad",
                    }}
                    aria-label={`Relay latency ${latencyLabel()}`}
                    title={
                        props.client.relayLatency() === null
                            ? "Relay latency not measured yet"
                            : `Best relay latency: ${props.client.relayLatency()} ms`
                    }
                    onClick={props.onSettings}
                >
                    <SignalIcon size={16} />
                    <span>{latencyLabel()}</span>
                </button>
            </header>

            <div class="sidebar-tabs" role="tablist" aria-label="Sidebar sections">
                <For each={SIDEBAR_TABS}>
                    {(item) => (
                        <button
                            type="button"
                            role="tab"
                            aria-selected={tab() === item.id}
                            classList={{ active: tab() === item.id }}
                            onClick={() => setTab(item.id)}
                        >
                            {item.title}
                        </button>
                    )}
                </For>
            </div>

            <Show
                when={tab() === "messages"}
                fallback={
                    <div class="mini-apps" role="tabpanel" aria-label="Mini Apps">
                        <div class="mini-apps-badge">
                            <AppsIcon size={30} />
                        </div>
                        <h2>Mini Apps</h2>
                        <p>
                            Small local web apps and games will live here,
                            with the same identity and relay permissions as
                            chat.
                        </p>
                    </div>
                }
            >
                <div class="sidebar-search">
                    <input
                        type="search"
                        placeholder="Search chats…"
                        aria-label="Search chats"
                        autocomplete="off"
                        spellcheck={false}
                        value={query()}
                        onInput={(event) =>
                            setQuery(event.currentTarget.value)
                        }
                    />
                </div>

                <nav class="room-list" aria-label="Conversations">
                    <For
                        each={inbox()}
                        fallback={
                            <div class="room-list-empty">
                                <strong>No conversations yet</strong>
                                <p>
                                    Tap + to start a message, create a room,
                                    or join one.
                                </p>
                            </div>
                        }
                    >
                        {(row) => (
                            <div
                                class="room-row"
                                classList={{ active: isActive(row) }}
                            >
                                <button
                                    type="button"
                                    class="room-row-main"
                                    onClick={() => openRow(row)}
                                >
                                    <Avatar
                                        publicKey={
                                            row.kind === "room"
                                                ? row.room.pub
                                                : row.peer
                                        }
                                        size={40}
                                        label={row.name}
                                    />
                                    <span class="room-row-copy">
                                        <span class="room-row-name">
                                            {row.name}
                                        </span>
                                        <span class="room-row-preview">
                                            {row.preview}
                                        </span>
                                    </span>
                                    <span class="room-row-meta">
                                        <span class="room-row-time">
                                            {row.ts ? formatTimeShort(row.ts) : ""}
                                        </span>
                                        <Show when={row.unread > 0}>
                                            <span class="room-row-unread">
                                                {row.unread > 99
                                                    ? "99+"
                                                    : row.unread}
                                            </span>
                                        </Show>
                                    </span>
                                </button>
                                <Show when={row.kind === "room"}>
                                    <button
                                        type="button"
                                        class="icon-button subtle room-row-menu"
                                        aria-label={`Actions for ${row.name}`}
                                        onClick={(event) => {
                                            const position = menuPosition(
                                                event.currentTarget,
                                            );
                                            setMenu({
                                                room: (row as Extract<
                                                    InboxRow,
                                                    { kind: "room" }
                                                >).room,
                                                ...position,
                                            });
                                        }}
                                    >
                                        <MoreIcon size={16} />
                                    </button>
                                </Show>
                            </div>
                        )}
                    </For>
                </nav>

                <button
                    type="button"
                    class="sidebar-fab"
                    aria-label="Start something new"
                    aria-haspopup="menu"
                    aria-expanded={composeMenu() !== null}
                    title="Start something new"
                    onClick={(event) => {
                        setComposeMenu(menuPositionAbove(event.currentTarget, 192));
                    }}
                >
                    <PlusIcon size={22} />
                </button>
            </Show>

            <Show when={menu()}>
                {(state) => (
                    <DropdownMenu
                        x={state().x}
                        y={state().y}
                        entries={entries(state().room)}
                        onClose={() => setMenu(null)}
                    />
                )}
            </Show>
            <Show when={composeMenu()}>
                {(state) => (
                    <DropdownMenu
                        x={state().x}
                        y={state().y}
                        entries={composeEntries}
                        onClose={() => setComposeMenu(null)}
                    />
                )}
            </Show>
        </aside>
    );
}
