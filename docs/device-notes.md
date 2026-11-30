# Device notes (Pixel 8, Android 17, toybox 0.8.13) — probed 2026-11-29

## Quoting — important
`adb shell <args…>` joins args with spaces and the **device shell re-parses them**.
Unquoted `(`/`'`/spaces break (`syntax error: unexpected '('`). Always pass ONE string
to `adb shell` and quote every value inside it with `shell_quote`:

    adb -s SERIAL shell "content query --uri content://media/external/file --projection _id:_data:... --where 'media_type IN (1,3)'"

## Devices
    0A1B2C3D4E5F6G         device usb:1048576X product:shiba model:Pixel_8 device:shiba transport_id:1

## MediaStore listing
Command (works):

    content query --uri content://media/external/file --projection _id:_data:relative_path:_display_name:_size:datetaken:date_modified:width:height:mime_type:orientation:duration --where 'media_type IN (1,3)'

Real rows (column name is `datetaken`, ms; `date_modified` s; `orientation` may be `NULL`):

    Row: 0 _id=1000000021, _data=/storage/emulated/0/DCIM/Camera/PXL_20250125_212305139.jpg, relative_path=DCIM/Camera/, _display_name=PXL_20250125_212305139.jpg, _size=2090207, datetaken=1737840185139, date_modified=1737840187, width=3648, height=2736, mime_type=image/jpeg, orientation=0
    Row: 1 _id=1000000023, _data=/storage/emulated/0/DCIM/PhotosEditor/PXL_20250125_175424648.MP~2.jpg, relative_path=DCIM/PhotosEditor/, _display_name=PXL_20250125_175424648.MP~2.jpg, _size=1190650, datetaken=1737840264000, date_modified=1737840466, width=2732, height=3642, mime_type=image/jpeg, orientation=NULL

- `duration` (ms) exists on `content://media/external/file` (probed 2026-11-29, read-only):
  videos e.g. `duration=3797`, `duration=15056`; images `duration=NULL` (→ `None`).
- Empty result prints `No result found.`
- Ids are large (`1000000021`) → u64.
- Trashed items are not returned by default (`--where 'is_trashed=1'` → `No result found.`).
- This phone: 8261 items. 4788 in `Android/media/com.whatsapp/WhatsApp/Media/WhatsApp Images/`, 2299 `DCIM/Camera/`, 319 `Pictures/Screenshots/`, plus WhatsApp Animated Gifs/Video, Download, Movies, …
- Motion photos: `…MP.jpg`, edited copies `…MP~2.jpg` (in `DCIM/PhotosEditor/`). No RAW/DNG on this phone, but keep pairing logic.

## stat + hash
    stat -c %s:%Y '<path>' && sha256sum '<path>'
    → 5742987:1737883604
      f3b93e67…d31  /storage/emulated/0/DCIM/Camera/PXL_20250126_092636137.MP.jpg

## Head / EXIF thumbnail
`adb exec-out "head -c 131072 '<path>'"` returns raw bytes. Pixel JPEG has APP1 Exif and a
second SOI at offset 1306 → an embedded EXIF thumbnail exists.

## EXIF details (viewer metadata)
`media_details` reads the first 256 KiB via `head -c 262144 '<path>'` (read-only) and parses
EXIF with kamadak-exif. Pixel 8 DCIM/Camera JPEG: Make `Google`, Model `Pixel 8`, LensModel
(`Pixel 8 front camera 2.74mm f/2.2`), FNumber, ExposureTime, ISO, FocalLength,
FocalLengthIn35mmFilm, DateTimeOriginal + OffsetTimeOriginal and GPS (incl. altitude).

## Pull
`adb pull -a <remote> <local>` preserves mtime (local mtime == remote `%Y`), sha256 identical.
~36 MB/s over USB.

## Trash (verified with our own pushed probe image, confirmed manually in Google Fotos → Papierkorb)
    content update --uri content://media/external/file/<ID> --bind is_trashed:i:1
- Exit 0, no output. The item then appears in Google Fotos → Papierkorb (recoverable).
- Afterwards the row is NOT returned by any shell query (default query hides trashed rows;
  `--where 'is_trashed=1'` → `No result found.`; `?includeTrashed=true` ignored;
  `--extra android:query-arg-match-trashed:i:1` rejected by the CLI because of the colon).
  The file is also invisible to the shell (FUSE hides `.trashed-*`).
- Therefore `is_trashed(id)` is implemented as: `content query … --where '_id=<ID>'` returns
  `No result found.` (row hidden ⇒ trashed or gone). Combined with the fact that the only
  write we ever issue is the `is_trashed:i:1` update, this confirms the move to trash.
- Registering a pushed file: `am broadcast -a android.intent.action.MEDIA_SCANNER_SCAN_FILE -d file:///sdcard/…`.

## Bulk trash (probed 2026-11-30 with our own pushed probe images only)
- A bulk update with a selection is refused, nothing changes:
  `content update --uri content://media/external/file --where '_id IN (…)' --bind is_trashed:i:1`
  → `IllegalArgumentException: Movement of content://media/external/file which isn't part of
  well-defined collection not allowed`; same for `…/images/media` and `…/video/media`.
- So trashing stays one `content update` per item URI. Each `content` call starts a JVM
  (~1.35 s). They parallelise well (8× `content query`: sequential 10.8 s, 8 parallel 1.6 s,
  16 parallel 1.8 s for 16 calls).
- Confirming with ONE query for many ids works:
  `content query --uri content://media/external/file --projection _id --where '_id IN (…)'`
  lists the ids that are still visible (= not trashed).
- Result (Pixel 8, direct USB): 16 items trashed + confirmed in 4.1 s (0.26 s/item) instead of
  ~2.7 s/item (update + query per item, sequential).

## adb server socket (stage 1) — probed 2026-11-29, read-only
The app talks to the adb **server** directly (`127.0.0.1:5037`, `ANDROID_ADB_SERVER_PORT`
respected) instead of spawning `adb` per call (`src-tauri/src/device/server.rs`). The CLI
backend (`AdbDevice`) remains as fallback when the socket cannot be reached even after one
`adb start-server`. Both run the SAME device commands (`device/common.rs`) with the same checks.

- Framing: request = 4 hex digits length + payload; reply `OKAY` or `FAIL` + 4 hex + message.
  `FAIL` messages are classified like CLI stderr: `device 'X' not found`, `device offline`,
  `no devices/emulators found` ⇒ Disconnected; `device unauthorized …` ⇒ Command.
- `host:version` → `0029` (41); `host:devices-l` → same text as `adb devices -l`.
- `host-serial:0A1B2C3D4E5F6G:features` → `shell_v2,cmd,stat_v2,ls_v2,…,sendrecv_v2,…`.
- `host:transport:<serial>` then on the same connection:
  - `shell,v2,raw:<cmd>` = `adb shell -T`: packets `[id u8][len u32 LE][data]`, 1 stdout,
    2 stderr, 3 exit (we send 4 = close-stdin right away, like the CLI with stdin at EOF).
    No exit packet before EOF ⇒ Disconnected. Without `shell_v2`: `shell:` (merged output, no
    exit code).
  - `content read` for an unknown thumbnail id prints the Java exception on **stderr** (exit 0);
    `exec-out` merged it into stdout. The server backend appends stderr when stdout is not a JPEG,
    so the error message is identical (`Error while accessing provider:media`).
  - `sync:` + `STA2` (72-byte reply: error, dev, ino, mode, nlink, uid, gid, size u64, atime,
    mtime, ctime; errno 2 ⇒ "failed to stat remote object '…': No such file or directory"),
    `RECV` → `DATA` (≤ 64 KiB) … `DONE` / `FAIL`, then `QUIT`. Local file is truncated and
    written, atime+mtime set to the remote mtime (like `pull -a`). Progress after every chunk;
    cancel stops between chunks (verified on the phone: 8.4 MB video cancelled after 1 MiB).
- Paths with spaces need no quoting in sync (raw bytes); shell commands are quoted with
  `shell_quote` exactly as before.

Measured (Pixel 8, USB, debug build, `speed_comparison` smoke test):

| operation                         | adb CLI      | adb server   | speedup |
|-----------------------------------|--------------|--------------|---------|
| 50× `stat_hash` (2 MB JPEG)       | 184 ms/call  | 153 ms/call  | 1.21×   |
| 50× `read_head` 64 KiB            | 122 ms/call  | 95 ms/call   | 1.29×   |
| 50× `is_trashed` (`content query`)| 1.34 s/call  | 1.31 s/call  | 1.02×   |
| `list_media` (8261 items)         | 2.08 s       | 2.10 s       | 1.0×    |
| pull 98.7 MB                      | 40.5 MB/s    | 39.2 MB/s    | 1.0×    |

The saving is the ~30 ms process spawn per call; everything else is device-side
(`content` starts an app_process JVM ≈ 1.3 s; sha256sum; USB bandwidth). The real gains are
byte progress inside large files and immediate cancel.

## Direct USB (stage 2) — probed 2026-11-29, read-only
Without a running adb server the app speaks the adb wire protocol to the phone itself
(`src-tauri/src/device/usb/`, crate `nusb` = IOKit on macOS; no `adb` needed at all).

- USB: the Pixel 8 exposes an interface class `0xFF` / subclass `0x42` / protocol `0x01` with one
  bulk IN and one bulk OUT endpoint. The USB serial number (`0A1B2C3D4E5F6G`) equals the adb serial.
  macOS claims are exclusive: while an adb server holds the interface the claim fails (and vice
  versa) — hence the backend order below.
- Messages: 24-byte LE header (`command, arg0, arg1, data_length, data_check, magic`), payload as
  a separate transfer (like the adb host). IN transfers are sized "one packet" for the header and
  "payload rounded up to max packet size" for the data, so a transfer never waits for the next
  message. We send `CNXN(0x01000001, 1 MiB, "host::features=shell_v2,cmd,stat_v2,ls_v2")`.
- Phone's CNXN (version 0x01000001, max_data 1 MiB):
  `device::ro.product.name=shiba;ro.product.model=Pixel 8;ro.product.device=shiba;features=…`.
  The model is listed like `adb devices -l` does (`Pixel 8`), so USB and adb-server device lists
  are identical.
- Auth: `AUTH TOKEN` (20 bytes) → `AUTH SIGNATURE` = PKCS#1 v1.5 over SHA-1 DigestInfo + token
  (OpenSSL `RSA_sign(NID_sha1, …)`). Key order: `~/.android/adbkey` (PKCS#8 PEM here; PKCS#1 also
  read; never written), then our own `pxlbldr-adbkey` (2048 bit, 0600, app data dir
  `~/Library/Application Support/xyz.oberbichler.pxlbldr/`, generated once ONLY if there is no adb key).
  **This Mac's `~/.android/adbkey` was accepted immediately — no prompt on the phone.**
  All keys rejected → `AUTH RSAPUBLICKEY` with the mincrypt struct
  (`len=64, n0inv, n[64], rr[64], e` LE, base64, `" pxlbldr@<host>\0"`); the phone asks
  „USB-Debugging zulassen?“, the device is listed as `unauthorized` (UI: „Zulassen“ tippen) and
  operations fail with `DeviceError::Unauthorized`; we wait 60 s for the CNXN, then start over.
  Our encoding of `~/.android/adbkey` equals adb's own `adbkey.pub` byte for byte
  (ignored test `android_pubkey_matches_adb_pub_file`).
- Streams: `OPEN(local, 0, "service\0")` → `OKAY(remote, local)`; data `WRTE`, each acknowledged
  by `OKAY`; one WRTE in flight per direction and stream (we do not announce `delayed_ack`); `CLSE`
  closes. Every OPEN becomes a `tokio::io::duplex` stream, so the SAME service code
  (`device/service.rs`: shell v2 demux, sync STA2/RECV, error classification) runs on the adb
  server socket and on USB. One connection per serial is shared; thumbnails open several streams
  in parallel over it.
- Unplug: the pending bulk transfer fails → connection dead → every open stream ends → callers
  get `Disconnected`; the device disappears from the next listing. Replug → new connection.
- Backend order (`backend.rs`): (1) an adb server that already runs (never stopped by us) unless
  we hold a USB connection ourselves; (2) direct USB; (3) only if USB is unusable (enumeration
  fails or the phone's interface is held by another program): `adb start-server` → server, else
  the CLI, else "adb nicht gefunden". The app no longer starts the adb server while USB works.

Measured (Pixel 8, debug build, `usb_smoke_then_server_parity`, read-only, 8260 items):

| operation                          | direct USB   | adb server   |
|------------------------------------|--------------|--------------|
| connect + list devices (first)     | 94–135 ms    | –            |
| `stat_hash` (2 MB JPEG)            | 152 ms/call  | 145 ms/call  |
| `read_head` 64 KiB                 | 89 ms/call   | 95 ms/call   |
| `is_trashed` (`content query`)     | 1.31 s/call  | 1.32 s/call  |
| `media_thumbnail` (`content read`) | 1.30 s/call  | 1.31 s/call  |
| `list_media`                       | 2.11 s       | 2.21 s       |
| pull 98.7 MB                       | 35.6 MB/s    | 37.1 MB/s    |
| 6 thumbnails in parallel           | 1.38 s total | –            |

Same device-side costs as stage 1; the gain is "works without adb installed".
Cancel mid-file over USB: stopped after 1 MiB of an 8.4 MB video, connection stays usable.
