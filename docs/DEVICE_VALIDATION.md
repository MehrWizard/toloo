# Device validation

This is the manual/hardware checklist for checks that emulators, Xvfb, and
desktop CI cannot cover. Nothing here runs in CI.

## Android

### Matrix

Cover at least:

- API 26/27 on a low-RAM device or emulator profile
- API 28/30 on a real device
- API 33/35 on a real device
- arm64-v8a and armeabi-v7a
- Gboard and the OEM keyboard (Samsung, Xiaomi, etc.)

### Capture a report

Install a release APK and collect baseline data:

```sh
bash app/scripts/android-device-check.sh \
  /path/to/toloo-app-<version>-android-arm64-v8a.apk \
  /tmp/toloo-device-report
```

The script records device/IME/display properties, install result, cold-start
timing, screenshots at 2/10/30 seconds, RSS samples, gfxinfo, thermal/battery
state, and full/crash logs. It does not judge visual correctness.

### Manual checklist

- **Identity:** create an identity, restart, and confirm the device-key vault
  opens without a passphrase; enable and remove a passphrase.
- **Relay:** add a real `ws`/`wss` relay, confirm the signal badge shows a
  latency, and restart to confirm persistence.
- **IME:** tap the composer; the keyboard must not cover the newest message.
  Switch to emoji, close it, and confirm focus returns to typing.
- **Emoji:** open the picker, switch all categories, search in English and
  Persian, insert at the cursor, and send. Confirm color glyphs on the device.
- **Multiline:** type 4–6 lines; the composer grows to its cap and scrolls.
- **Selection:** long-press a message, drag across messages, copy, delete, and
  cancel. Confirm Back exits selection before leaving the chat.
- **Navigation:** Back from chat returns to the inbox; Back from the inbox
  exits; rotation preserves the active room and draft.
- **Notifications:** enable notifications; background the app; send a message
  from a second identity. Toggle sender/preview privacy and repeat.
- **Relay hosting:** start the local relay, verify a second client can connect
  through the LAN address, background the app, and observe whether the
  foreground service keeps the socket alive. Check OEM battery killers.
- **Files:** use Import/Export with the Android Storage Access Framework,
  including cancel and a read-only document provider.
- **Memory/thermal:** run a 30-minute session with several rooms; record RSS,
  battery temperature, and whether the process is killed in the background.

### Known hardware-only failures to watch

- OEM process killers terminating the `:relay` service
- Renderer differences on old Adreno/Mali GPUs
- IME animation frames that are not visible in emulator screenshots
- Notification channel/permission differences on API 33+
- ARMv7 memory pressure and APK cold-start time

## Desktop

### Synthetic CI coverage

`App → Desktop portal smoke (Xvfb)` runs the Linux app under Xvfb with a real
session bus, `xdg-desktop-portal`, `xdg-desktop-portal-gtk`, Openbox, and
Dunst. It asserts:

- `org.freedesktop.portal.FileChooser.OpenFile`
- `org.freedesktop.portal.FileChooser.SaveFile`
- `org.freedesktop.Notifications.Notify` with the expected body

The artifacts include the portal/dunst logs and screenshots showing the GTK
file chooser and the desktop notification. This validates integration, not
interactive desktop UX; the manual checks below are still required.

### Linux (real portal)

Run the packaged Linux app in a normal desktop session, not Xvfb:

- Open File → Import/Export and confirm the `xdg-desktop-portal` dialog opens,
  cancels, and returns the selected path.
- Trigger a background message and confirm `notify-rust` uses the desktop
  notification daemon, including sender/content privacy settings.
- Start the local relay host, connect another client, then close the app and
  confirm the socket is released.

### macOS

- Confirm the native open/save panels use NSOpenPanel/NSSavePanel and work
  with sandboxed/read-only locations.
- Confirm UserNotifications permission prompt, delivery while backgrounded,
  and privacy toggles.
- Check the relay host firewall prompt and socket cleanup on quit.

### Windows

- Confirm the WinRT toast appears in Action Center and respects privacy
  toggles.
- Confirm `IFileDialog` open/save works with long paths and Unicode names.
- Confirm the relay host starts/stops and releases the port.

## Performance capture

For every physical Android run, record:

- Cold start from `am start -W` (`TotalTime`, `WaitTime`)
- `dumpsys meminfo` TOTAL PSS at 2/10/30 seconds
- `dumpsys gfxinfo` frame counts and jank percentage
- Battery temperature from `dumpsys thermalservice`
- Behavior after 30 minutes idle/background
- APK size and ABI

Do not compare emulator performance numbers with physical devices; use
physical numbers only for release decisions.
