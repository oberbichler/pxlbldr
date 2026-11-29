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
