//! Tauri commands, app state, export events and the `thumb` / `original` protocols.
//!
//! Safety rules enforced here (on top of `trash.rs`):
//! - `trash_export` and `trash_entries` re-list the connected devices right before acting and
//!   refuse unless the bound serial is connected (state `device`) and is the serial of the
//!   currently loaded library.
//! - A completed export can be moved to the trash at most once (it is taken out of the store).
//! - A cancelled export is never moved to the trash ("Abbruch → nichts gelöscht").
//! - Unknown entry ids fail the whole request before anything is done on the phone.
//! - Exports and trash runs exclude each other; only one of each at a time.
use crate::details::{DETAILS_HEAD_BYTES, MediaDetails, details_from_head};
use crate::device::{
    AnyDevice, Backend, Device, DeviceError, DeviceInfo, DeviceState, RawMedia, StorageInfo,
};
use crate::export::plan::{create_export_dir, plan_targets};
use crate::export::run::{ExportReport, FileOutcome, run_export};
use crate::export::template::{self, Sample, TokenGroup};
use crate::media::{Entry, build_entries, local_datetime, local_ms};
use crate::thumbs::{ThumbService, image_response, not_found, parse_thumb_uri};
use crate::trash::{TrashProgress, TrashReport, trash_items, trash_verified};
use chrono::{Local, NaiveDateTime};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tauri::http::{Request, Response};
use tauri::{AppHandle, Emitter, Manager, Runtime, State, UriSchemeContext, UriSchemeResponder};

pub const ADB_NOT_FOUND: &str = "adb wurde nicht gefunden. Bitte Android Platform-Tools installieren (brew install android-platform-tools) oder das Programm über „adb auswählen …“ angeben.";
pub const UNAUTHORIZED: &str = "Am Handy „Zulassen“ tippen: Das Handy fragt „USB-Debugging zulassen?“ (am besten „Immer von diesem Computer zulassen“ ankreuzen).";
pub const WRONG_DEVICE: &str = "Anderes Gerät verbunden – Löschen abgebrochen";
pub const NOT_CONNECTED: &str = "Handy nicht verbunden – bitte anschließen und erneut versuchen.";
pub const EXPORT_CANCELLED: &str = "Export wurde abgebrochen – es wird nichts gelöscht.";
const NO_LIBRARY: &str = "Für dieses Gerät ist keine Bibliothek geladen. Bitte neu laden.";
const EXPORT_RUNNING: &str = "Es läuft bereits ein Export";
const EXPORT_RUNNING_NO_TRASH: &str =
    "Es läuft gerade ein Export – bitte warten, bis er beendet ist.";
const TRASH_RUNNING: &str = "Es wird gerade in den Papierkorb verschoben – bitte warten.";
const EXPORT_UNKNOWN: &str = "Export nicht gefunden oder bereits in den Papierkorb verschoben";
const NOTHING_SELECTED: &str = "Keine Einträge ausgewählt";

pub const EVENT_PROGRESS: &str = "export-progress";
pub const EVENT_DONE: &str = "export-done";
pub const EVENT_TRASH_PROGRESS: &str = "trash-progress";

/// German message for a device error.
pub fn device_error(e: &DeviceError) -> String {
    match e {
        DeviceError::AdbNotFound => ADB_NOT_FOUND.to_string(),
        DeviceError::Disconnected => "Das Handy ist nicht mehr verbunden.".to_string(),
        DeviceError::Unauthorized => UNAUTHORIZED.to_string(),
        DeviceError::Command(s) => format!("adb-Befehl fehlgeschlagen: {s}"),
        DeviceError::Parse(s) => format!("Antwort des Handys nicht lesbar: {s}"),
        DeviceError::Cancelled => "Abgebrochen".to_string(),
        DeviceError::Io(e) => format!("Ein-/Ausgabefehler: {e}"),
    }
}

/// Poison-tolerant lock (a panicked holder must not take the whole app down).
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

// ---------------------------------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Library {
    pub entries: Vec<Entry>,
    /// Number of entries (a RAW pair counts once).
    pub total_count: usize,
    /// Sum of all file sizes in bytes.
    pub total_size: u64,
    /// How the phone was reached: `"adb-server"` (socket) or `"adb-cli"` (fallback).
    pub transport: &'static str,
    /// Phone storage (user-data partition); `None` when it could not be read.
    pub storage: Option<StorageInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedItem {
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSummary {
    pub export_id: String,
    pub export_dir: String,
    /// Entries ALL of whose members were verified (none failed).
    pub verified_entry_ids: Vec<u64>,
    pub failed: Vec<FailedItem>,
    pub cancelled: bool,
    /// The run stopped early because the phone was no longer reachable.
    pub connection_lost: bool,
    pub manifest_finalized: bool,
}

/// A completed export, kept so its verified items can be moved to the trash once.
#[derive(Debug, Clone)]
pub struct StoredExport {
    pub serial: String,
    /// The entries the user selected for this export.
    pub entries: Vec<Entry>,
    pub report: ExportReport,
}

// ---------------------------------------------------------------------------------------------
// Pure logic
// ---------------------------------------------------------------------------------------------

/// The entries for `ids` (request order, duplicates dropped). Any unknown id fails the whole
/// request; an empty selection is an error.
pub fn select_entries(all: &[Entry], ids: &[u64]) -> Result<Vec<Entry>, String> {
    let by_id: HashMap<u64, &Entry> = all.iter().map(|e| (e.id, e)).collect();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for id in ids {
        let e = by_id
            .get(id)
            .ok_or_else(|| format!("Unbekannter Eintrag {id}. Bitte Bibliothek neu laden."))?;
        if seen.insert(*id) {
            out.push((*e).clone());
        }
    }
    if out.is_empty() {
        return Err(NOTHING_SELECTED.to_string());
    }
    Ok(out)
}

/// All member ids of `entries`, in order, without duplicates.
pub fn member_ids(entries: &[Entry]) -> Vec<u64> {
    let mut seen = HashSet::new();
    entries
        .iter()
        .flat_map(|e| e.members.iter().copied())
        .filter(|id| seen.insert(*id))
        .collect()
}

/// The listed `RawMedia` for each member id; any missing id fails the whole request.
pub fn member_items(items: &HashMap<u64, RawMedia>, ids: &[u64]) -> Result<Vec<RawMedia>, String> {
    ids.iter()
        .map(|id| {
            items
                .get(id)
                .cloned()
                .ok_or_else(|| format!("Unbekanntes Element {id}. Bitte Bibliothek neu laden."))
        })
        .collect()
}

/// Device binding: `expected` must be connected and authorized (fresh `adb devices` listing)
/// AND be the serial of the currently loaded library. When no usable device is connected at
/// all the error says so (`NOT_CONNECTED`), otherwise it is `WRONG_DEVICE`.
pub fn check_device_binding(
    devices: &[DeviceInfo],
    expected: &str,
    current: Option<&str>,
) -> Result<(), String> {
    let ready = |serial: &str| {
        devices
            .iter()
            .any(|d| d.serial == serial && d.state == DeviceState::Device)
    };
    if ready(expected) && current == Some(expected) {
        Ok(())
    } else if !devices.iter().any(|d| d.state == DeviceState::Device) {
        Err(NOT_CONNECTED.to_string())
    } else {
        Err(WRONG_DEVICE.to_string())
    }
}

/// Member ids to trash for `trash_entries`, after the device-binding check. Nothing is
/// returned unless every id is known.
pub fn plan_trash_entries(
    devices: &[DeviceInfo],
    serial: &str,
    loaded_serial: Option<&str>,
    loaded_entries: &[Entry],
    entry_ids: &[u64],
) -> Result<Vec<Vec<u64>>, String> {
    check_device_binding(devices, serial, loaded_serial)?;
    Ok(member_groups(&select_entries(loaded_entries, entry_ids)?))
}

/// Member ids per entry (a RAW pair is one group); ids already in an earlier group are dropped.
pub fn member_groups(entries: &[Entry]) -> Vec<Vec<u64>> {
    let mut seen = HashSet::new();
    entries
        .iter()
        .map(|e| {
            e.members
                .iter()
                .copied()
                .filter(|id| seen.insert(*id))
                .collect::<Vec<_>>()
        })
        .filter(|g| !g.is_empty())
        .collect()
}

/// The `export-done` payload. Same eligibility rule as `trash_verified`: an entry counts as
/// verified only if every member has a `Verified` result and none has a `Failed` one.
pub fn build_summary(
    export_id: &str,
    report: &ExportReport,
    entries: &[Entry],
    items: &HashMap<u64, RawMedia>,
) -> ExportSummary {
    let failed_ids: HashSet<u64> = report
        .results
        .iter()
        .filter(|(_, o)| matches!(o, FileOutcome::Failed { .. }))
        .map(|(id, _)| *id)
        .collect();
    let verified_ids: HashSet<u64> = report
        .results
        .iter()
        .filter(|(id, o)| matches!(o, FileOutcome::Verified { .. }) && !failed_ids.contains(id))
        .map(|(id, _)| *id)
        .collect();
    let verified_entry_ids = entries
        .iter()
        .filter(|e| !e.members.is_empty() && e.members.iter().all(|m| verified_ids.contains(m)))
        .map(|e| e.id)
        .collect();
    let failed = report
        .results
        .iter()
        .filter_map(|(id, o)| match o {
            FileOutcome::Failed { reason } => Some(FailedItem {
                name: items
                    .get(id)
                    .map_or_else(|| format!("#{id}"), |m| m.name.clone()),
                reason: reason.clone(),
            }),
            FileOutcome::Verified { .. } => None,
        })
        .collect();
    ExportSummary {
        export_id: export_id.to_string(),
        export_dir: report.export_dir.to_string_lossy().into_owned(),
        verified_entry_ids,
        failed,
        cancelled: report.cancelled,
        connection_lost: report.connection_lost,
        manifest_finalized: report.manifest_finalized,
    }
}

/// `base`, or `base #2`, `base #3`, … — the first key not in `taken`.
pub fn unique_key(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    (2u32..)
        .map(|n| format!("{base} #{n}"))
        .find(|k| !taken(k))
        .expect("unbounded")
}

/// Core of `trash_export`: takes the stored export out (so it runs at most once), refuses a
/// cancelled export, checks the device binding against the fresh `devices` listing, and only
/// then trashes. On a failed device check nothing was done on the phone, so the export is put
/// back for a retry.
pub async fn trash_export_with<D: Device>(
    exports: &Mutex<HashMap<String, StoredExport>>,
    export_id: &str,
    devices: Result<Vec<DeviceInfo>, String>,
    current_serial: Option<&str>,
    dev_for: impl FnOnce(&str) -> Arc<D>,
    cancel: &AtomicBool,
    on_progress: impl FnMut(TrashProgress),
) -> Result<TrashReport, String> {
    let stored = lock(exports)
        .remove(export_id)
        .ok_or_else(|| EXPORT_UNKNOWN.to_string())?;
    if stored.report.cancelled {
        // Spec: "Abbruch während des Kopierens → nichts gelöscht". Never trashable.
        return Err(EXPORT_CANCELLED.to_string());
    }
    let check = devices.and_then(|d| check_device_binding(&d, &stored.serial, current_serial));
    if let Err(e) = check {
        lock(exports).insert(export_id.to_string(), stored);
        return Err(e);
    }
    let dev = dev_for(&stored.serial);
    Ok(trash_verified(&*dev, &stored.entries, &stored.report, cancel, on_progress).await)
}

// ---------------------------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------------------------

/// The last loaded library for one device.
struct Session {
    serial: String,
    backend: Backend,
    dev: Arc<AnyDevice>,
    thumbs: Arc<ThumbService<AnyDevice>>,
    items: HashMap<u64, RawMedia>,
    entries: Vec<Entry>,
}

struct Running {
    export_id: String,
    cancel: Arc<AtomicBool>,
}

pub struct AppState {
    cache_dir: PathBuf,
    adb_override: Mutex<Option<PathBuf>>,
    session: Mutex<Option<Arc<Session>>>,
    running: Mutex<Option<Running>>,
    /// Cancel flag of the trash run in progress, if any.
    trashing: Mutex<Option<Arc<AtomicBool>>>,
    exports: Mutex<HashMap<String, StoredExport>>,
}

impl AppState {
    pub fn new(cache_dir: PathBuf) -> Self {
        Self {
            cache_dir,
            adb_override: Mutex::new(None),
            session: Mutex::new(None),
            running: Mutex::new(None),
            trashing: Mutex::new(None),
            exports: Mutex::new(HashMap::new()),
        }
    }

    /// Claims the trash slot: refused while an export or another trash run is in progress.
    /// The slot is released when the guard is dropped.
    pub fn begin_trash(&self) -> Result<TrashGuard<'_>, String> {
        let running = lock(&self.running);
        if running.is_some() {
            return Err(EXPORT_RUNNING_NO_TRASH.to_string());
        }
        let mut trashing = lock(&self.trashing);
        if trashing.is_some() {
            return Err(TRASH_RUNNING.to_string());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        *trashing = Some(cancel.clone());
        Ok(TrashGuard {
            state: self,
            cancel,
        })
    }

    /// Asks the running trash (if any) to stop before its next item.
    pub fn cancel_trash(&self) {
        if let Some(c) = &*lock(&self.trashing) {
            c.store(true, Ordering::SeqCst);
        }
    }

    /// adb server socket if reachable (started if needed), else the adb CLI.
    async fn backend(&self) -> Result<Backend, String> {
        let custom = lock(&self.adb_override).clone();
        Backend::detect(custom.as_deref())
            .await
            .map_err(|e| device_error(&e))
    }

    fn session(&self) -> Option<Arc<Session>> {
        lock(&self.session).clone()
    }

    fn session_for(&self, serial: &str) -> Result<Arc<Session>, String> {
        self.session()
            .filter(|s| s.serial == serial)
            .ok_or_else(|| NO_LIBRARY.to_string())
    }
}

/// Holds the trash slot; releases it on drop.
pub struct TrashGuard<'a> {
    state: &'a AppState,
    pub cancel: Arc<AtomicBool>,
}

impl Drop for TrashGuard<'_> {
    fn drop(&mut self) {
        *lock(&self.state.trashing) = None;
    }
}

/// Clears the running-export slot when the export task ends (also on unwind).
struct RunningGuard<R: Runtime>(AppHandle<R>);

impl<R: Runtime> Drop for RunningGuard<R> {
    fn drop(&mut self) {
        if let Some(st) = self.0.try_state::<AppState>() {
            *lock(&st.running) = None;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------------------------

#[tauri::command]
pub async fn list_devices(state: State<'_, AppState>) -> Result<Vec<DeviceInfo>, String> {
    let backend = state.backend().await?;
    backend.list_devices().await.map_err(|e| device_error(&e))
}

#[tauri::command]
pub async fn load_library(state: State<'_, AppState>, serial: String) -> Result<Library, String> {
    let backend = state.backend().await?;
    let dev = Arc::new(backend.device(&serial));
    let items = dev.list_media().await.map_err(|e| device_error(&e))?;
    let entries = build_entries(&items, &Local);
    let total_size = items.iter().map(|m| m.size).sum();
    let thumbs = match state.session() {
        Some(prev) if prev.serial == serial && prev.backend == backend => prev.thumbs.clone(),
        _ => Arc::new(ThumbService::new(
            dev.clone(),
            serial.clone(),
            state.cache_dir.clone(),
        )),
    };
    let library = Library {
        total_count: entries.len(),
        total_size,
        entries: entries.clone(),
        transport: backend.name(),
        storage: dev.storage().await.ok(),
    };
    *lock(&state.session) = Some(Arc::new(Session {
        serial,
        backend,
        dev,
        thumbs,
        items: items.into_iter().map(|m| (m.id, m)).collect(),
        entries,
    }));
    Ok(library)
}

#[tauri::command]
pub async fn start_export(
    app: AppHandle,
    state: State<'_, AppState>,
    serial: String,
    entry_ids: Vec<u64>,
    parent_dir: String,
    template: String,
) -> Result<String, String> {
    template::validate(&template).map_err(|e| format!("Ungültige Export-Vorlage: {e}"))?;
    let session = state.session_for(&serial)?;
    let parent = PathBuf::from(&parent_dir);
    if !parent.is_absolute() || !parent.is_dir() {
        return Err(format!("Zielordner nicht gefunden: {parent_dir}"));
    }
    let entries = select_entries(&session.entries, &entry_ids)?;
    let items = member_items(&session.items, &member_ids(&entries))?;
    let with_times: Vec<(RawMedia, NaiveDateTime)> = items
        .iter()
        .map(|m| (m.clone(), local_datetime(m, &Local)))
        .collect();
    let plan = plan_targets(&with_times, &template)
        .map_err(|e| format!("Ungültige Export-Vorlage: {e}"))?;
    let cancel = Arc::new(AtomicBool::new(false));

    let (export_id, export_dir) = {
        let mut running = lock(&state.running);
        if running.is_some() {
            return Err(EXPORT_RUNNING.to_string());
        }
        if lock(&state.trashing).is_some() {
            return Err(TRASH_RUNNING.to_string());
        }
        let dir = create_export_dir(&parent, Local::now().naive_local())
            .map_err(|e| format!("Exportordner konnte nicht angelegt werden: {e}"))?;
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        // Same folder name under another parent: keep stored exports apart.
        let id = {
            let exports = lock(&state.exports);
            unique_key(&name, |k| exports.contains_key(k))
        };
        *running = Some(Running {
            export_id: id.clone(),
            cancel: cancel.clone(),
        });
        (id, dir)
    };

    let items_by_id: HashMap<u64, RawMedia> = items.into_iter().map(|m| (m.id, m)).collect();
    let dev = session.dev.clone();
    let id = export_id.clone();
    tauri::async_runtime::spawn(async move {
        let guard = RunningGuard(app.clone());
        let report = run_export(&*dev, plan, &export_dir, &cancel, |p| {
            let _ = app.emit(EVENT_PROGRESS, &p);
        })
        .await;
        let summary = build_summary(&id, &report, &entries, &items_by_id);
        if let Some(st) = app.try_state::<AppState>() {
            lock(&st.exports).insert(
                id,
                StoredExport {
                    serial,
                    entries,
                    report,
                },
            );
        }
        drop(guard);
        let _ = app.emit(EVENT_DONE, &summary);
    });
    Ok(export_id)
}

/// One file to preview a template with (fields of a library entry).
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateSample {
    pub name: String,
    pub rel_dir: String,
    pub mime: String,
    pub sort_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenExample {
    pub token: char,
    pub label: &'static str,
    pub hint: Option<&'static str>,
    pub group: TokenGroup,
    pub example: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplatePreview {
    /// Template error (German sentence); `paths` is empty then.
    pub error: Option<String>,
    /// Relative target path per sample (without the export folder).
    pub paths: Vec<String>,
    /// All placeholders with their value for the first sample.
    pub tokens: Vec<TokenExample>,
    pub default_template: &'static str,
}

/// A typical Pixel camera photo, taken at the time its name says (in `tz`).
fn fallback_sample<Tz: chrono::TimeZone>(tz: &Tz) -> TemplateSample {
    TemplateSample {
        name: "PXL_20261129_143205123.jpg".into(),
        rel_dir: "DCIM/Camera/".into(),
        mime: "image/jpeg".into(),
        sort_ms: tz
            .with_ymd_and_hms(2026, 11, 29, 14, 32, 5)
            .single()
            .map_or(0, |d| d.timestamp_millis()),
    }
}

/// Renders `template` for up to a few samples (the UI passes library entries; none ⇒ a typical
/// Pixel camera photo). Pure: never touches the phone or the disk.
#[tauri::command]
pub fn template_preview(template: String, samples: Vec<TemplateSample>) -> TemplatePreview {
    template_preview_in(&template, samples, &Local)
}

fn template_preview_in<Tz: chrono::TimeZone>(
    template: &str,
    mut samples: Vec<TemplateSample>,
    tz: &Tz,
) -> TemplatePreview {
    samples.truncate(5);
    if samples.is_empty() {
        samples.push(fallback_sample(tz));
    }
    fn as_sample<'a, Tz: chrono::TimeZone>(s: &'a TemplateSample, tz: &Tz) -> Sample<'a> {
        Sample {
            when: local_ms(s.sort_ms, tz),
            name: &s.name,
            rel_dir: &s.rel_dir,
            mime: &s.mime,
        }
    }
    let first = as_sample(&samples[0], tz);
    let tokens = template::TOKENS
        .iter()
        .map(|t| TokenExample {
            token: t.token,
            label: t.label,
            hint: t.hint,
            group: t.group,
            example: template::token_value(t.token, &first).unwrap_or_default(),
        })
        .collect();
    let (error, paths) = match template::validate(template) {
        Err(e) => (Some(e), Vec::new()),
        Ok(()) => (
            None,
            samples
                .iter()
                .filter_map(|s| template::render(template, &as_sample(s, tz)).ok())
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
        ),
    };
    TemplatePreview {
        error,
        paths,
        tokens,
        default_template: template::DEFAULT_TEMPLATE,
    }
}

#[tauri::command]
pub fn cancel_export(state: State<'_, AppState>, export_id: String) -> Result<(), String> {
    match &*lock(&state.running) {
        Some(r) if r.export_id == export_id => {
            r.cancel.store(true, Ordering::SeqCst);
            Ok(())
        }
        _ => Err("Kein laufender Export mit dieser Kennung".to_string()),
    }
}

#[tauri::command]
pub async fn trash_export(
    app: AppHandle,
    state: State<'_, AppState>,
    export_id: String,
) -> Result<TrashReport, String> {
    let guard = state.begin_trash()?;
    let backend = state.backend().await?;
    let devices = backend.list_devices().await.map_err(|e| device_error(&e));
    let current = state.session().map(|s| s.serial.clone());
    trash_export_with(
        &state.exports,
        &export_id,
        devices,
        current.as_deref(),
        |serial| Arc::new(backend.device(serial)),
        &guard.cancel,
        |p| {
            let _ = app.emit(EVENT_TRASH_PROGRESS, &p);
        },
    )
    .await
}

#[tauri::command]
pub async fn trash_entries(
    app: AppHandle,
    state: State<'_, AppState>,
    serial: String,
    entry_ids: Vec<u64>,
) -> Result<TrashReport, String> {
    let guard = state.begin_trash()?;
    let backend = state.backend().await?;
    let devices = backend.list_devices().await.map_err(|e| device_error(&e))?;
    let session = state.session().ok_or_else(|| NO_LIBRARY.to_string())?;
    let members = plan_trash_entries(
        &devices,
        &serial,
        Some(&session.serial),
        &session.entries,
        &entry_ids,
    )?;
    // `session.dev` is bound to `session.serial`, which the check proved equals `serial`.
    Ok(trash_items(&*session.dev, &members, &guard.cancel, |p| {
        let _ = app.emit(EVENT_TRASH_PROGRESS, &p);
    })
    .await)
}

/// Stops the running trash before its next item; a no-op when none is running.
#[tauri::command]
pub fn cancel_trash(state: State<'_, AppState>) {
    state.cancel_trash();
}

#[tauri::command]
pub fn set_adb_path(state: State<'_, AppState>, path: Option<String>) -> Result<(), String> {
    let path = path.map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
    if let Some(p) = &path
        && !Path::new(p).is_file()
    {
        return Err(format!("adb nicht gefunden unter: {p}"));
    }
    *lock(&state.adb_override) = path.map(PathBuf::from);
    Ok(())
}

/// Local cached copy of the original (used for videos via the asset protocol).
#[tauri::command]
pub async fn original_path(
    state: State<'_, AppState>,
    serial: String,
    id: u64,
) -> Result<String, String> {
    let session = state.session_for(&serial)?;
    let item = session
        .items
        .get(&id)
        .ok_or_else(|| format!("Unbekanntes Element {id}. Bitte Bibliothek neu laden."))?;
    let path = session
        .thumbs
        .get_original(item)
        .await
        .map_err(|e| format!("Original konnte nicht geladen werden: {e}"))?;
    Ok(path.to_string_lossy().into_owned())
}

/// Local path of the video inside a motion photo (extracted once from the cached original, next
/// to it). Read-only on the phone. Fails if the item has no embedded video.
#[tauri::command]
pub async fn motion_video_path(
    state: State<'_, AppState>,
    serial: String,
    id: u64,
) -> Result<String, String> {
    let original = original_path(state, serial, id).await?;
    let path = tauri::async_runtime::spawn_blocking(move || {
        crate::motion::extract_motion_video(Path::new(&original))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("Bewegung konnte nicht gelesen werden: {e}"))?
    .ok_or_else(|| "Dieses Foto enthält kein Bewegungsvideo.".to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

/// EXIF capture details of one item (read-only: parses the first 256 KiB of the file).
/// Videos and files without readable EXIF yield empty details, not an error.
#[tauri::command]
pub async fn media_details(
    state: State<'_, AppState>,
    serial: String,
    id: u64,
) -> Result<MediaDetails, String> {
    let session = state.session_for(&serial)?;
    let item = session
        .items
        .get(&id)
        .ok_or_else(|| format!("Unbekanntes Element {id}. Bitte Bibliothek neu laden."))?;
    if !item.mime.starts_with("image/") {
        return Ok(MediaDetails::default());
    }
    let head = session
        .dev
        .read_head(&item.path, DETAILS_HEAD_BYTES)
        .await
        .map_err(|e| device_error(&e))?;
    Ok(details_from_head(&head))
}

// ---------------------------------------------------------------------------------------------
// Protocols
// ---------------------------------------------------------------------------------------------

/// Resolve `<scheme>://localhost/<serial>/<id>` against the loaded library.
fn lookup<R: Runtime>(app: &AppHandle<R>, uri: &str) -> Option<(Arc<Session>, RawMedia)> {
    let (serial, id) = parse_thumb_uri(uri)?;
    let session = app.try_state::<AppState>()?.session()?;
    if session.serial != serial {
        return None;
    }
    let item = session.items.get(&id)?.clone();
    Some((session, item))
}

async fn serve_thumb<R: Runtime>(app: &AppHandle<R>, uri: &str) -> Response<Vec<u8>> {
    let Some((session, item)) = lookup(app, uri) else {
        return not_found();
    };
    match session.thumbs.get(&item).await {
        Ok(bytes) => image_response(bytes, "image/jpeg"),
        Err(_) => not_found(),
    }
}

/// Images only; videos go through `original_path` + the asset protocol.
async fn serve_original<R: Runtime>(app: &AppHandle<R>, uri: &str) -> Response<Vec<u8>> {
    let Some((session, item)) = lookup(app, uri) else {
        return not_found();
    };
    if !item.mime.starts_with("image/") {
        return not_found();
    }
    let Ok(path) = session.thumbs.get_original(&item).await else {
        return not_found();
    };
    match tokio::fs::read(&path).await {
        Ok(bytes) => image_response(bytes, &item.mime),
        Err(_) => not_found(),
    }
}

pub fn thumb_protocol<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    req: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let app = ctx.app_handle().clone();
    let uri = req.uri().to_string();
    tauri::async_runtime::spawn(async move {
        responder.respond(serve_thumb(&app, &uri).await);
    });
}

pub fn original_protocol<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    req: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let app = ctx.app_handle().clone();
    let uri = req.uri().to_string();
    tauri::async_runtime::spawn(async move {
        responder.respond(serve_original(&app, &uri).await);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::fake::{FakeDevice, media};
    use crate::export::run::Progress;
    use chrono::Utc;

    const MTIME: i64 = 1_732_870_000;
    const COVER: &str = "DCIM/Camera/PXL_20261129_1.RAW-01.COVER.jpg";
    const DNG: &str = "DCIM/Camera/PXL_20261129_1.RAW-02.ORIGINAL.dng";
    const A: &str = "DCIM/Camera/IMG_A.jpg";
    const B: &str = "DCIM/Camera/IMG_B.jpg";
    const SERIAL: &str = "PIXEL1";

    fn bytes(n: u8) -> Vec<u8> {
        (0..4_000u32).map(|i| (i as u8).wrapping_mul(n)).collect()
    }

    /// Photos A (1), B (2) and a RAW pair COVER (3) + DNG (4).
    fn phone() -> FakeDevice {
        let d = FakeDevice::new();
        d.add(media(1, A), bytes(3), MTIME);
        d.add(media(2, B), bytes(5), MTIME + 1);
        d.add(media(3, COVER), bytes(7), MTIME + 2);
        d.add(media(4, DNG), bytes(9), MTIME + 3);
        d
    }

    fn dev(serial: &str, state: DeviceState) -> DeviceInfo {
        DeviceInfo {
            serial: serial.into(),
            state,
            model: None,
        }
    }

    fn connected() -> Vec<DeviceInfo> {
        vec![dev(SERIAL, DeviceState::Device)]
    }

    async fn library(d: &FakeDevice) -> (Vec<Entry>, HashMap<u64, RawMedia>) {
        let items = d.list_media().await.unwrap();
        let entries = build_entries(&items, &Utc);
        (entries, items.into_iter().map(|m| (m.id, m)).collect())
    }

    fn verified(id: u64) -> (u64, FileOutcome) {
        (
            id,
            FileOutcome::Verified {
                remote_path: format!("p{id}"),
                rel_target: PathBuf::from(format!("t{id}")),
                sha256: "x".into(),
                size: 1,
            },
        )
    }

    fn failed(id: u64, reason: &str) -> (u64, FileOutcome) {
        (
            id,
            FileOutcome::Failed {
                reason: reason.into(),
            },
        )
    }

    fn report(results: Vec<(u64, FileOutcome)>, cancelled: bool) -> ExportReport {
        ExportReport {
            export_id: "E".into(),
            export_dir: PathBuf::from("/x/E"),
            results,
            cancelled,
            connection_lost: false,
            manifest_finalized: true,
        }
    }

    // --- selection ----------------------------------------------------------------------

    #[tokio::test]
    async fn select_expands_raw_pair_and_dedups() {
        let (entries, _) = library(&phone()).await;
        let sel = select_entries(&entries, &[3, 1, 3]).unwrap();
        assert_eq!(sel.iter().map(|e| e.id).collect::<Vec<_>>(), vec![3, 1]);
        assert_eq!(member_ids(&sel), vec![3, 4, 1]);
    }

    #[tokio::test]
    async fn unknown_id_fails_whole_selection() {
        let (entries, _) = library(&phone()).await;
        // 4 is a member (DNG), not an entry id.
        assert!(select_entries(&entries, &[1, 4]).is_err());
        assert!(select_entries(&entries, &[1, 99]).is_err());
        assert_eq!(select_entries(&entries, &[]).unwrap_err(), NOTHING_SELECTED);
    }

    #[tokio::test]
    async fn member_items_requires_all() {
        let (_, items) = library(&phone()).await;
        assert_eq!(member_items(&items, &[1, 4]).unwrap().len(), 2);
        assert!(member_items(&items, &[1, 42]).is_err());
    }

    // --- device binding -----------------------------------------------------------------

    #[test]
    fn binding_requires_connected_authorized_and_loaded() {
        assert!(check_device_binding(&connected(), SERIAL, Some(SERIAL)).is_ok());
        let both = vec![
            dev("OTHER", DeviceState::Device),
            dev(SERIAL, DeviceState::Device),
        ];
        assert!(check_device_binding(&both, SERIAL, Some(SERIAL)).is_ok());
        for (devices, current, want) in [
            (
                vec![dev("OTHER", DeviceState::Device)],
                Some(SERIAL),
                WRONG_DEVICE,
            ),
            (connected(), Some("OTHER"), WRONG_DEVICE),
            (connected(), None, WRONG_DEVICE),
            // No usable phone at all: "not connected", not "other device".
            (vec![], Some(SERIAL), NOT_CONNECTED),
            (
                vec![dev(SERIAL, DeviceState::Unauthorized)],
                Some(SERIAL),
                NOT_CONNECTED,
            ),
            (
                vec![dev(SERIAL, DeviceState::Offline)],
                Some(SERIAL),
                NOT_CONNECTED,
            ),
            (vec![], None, NOT_CONNECTED),
        ] {
            assert_eq!(
                check_device_binding(&devices, SERIAL, current).unwrap_err(),
                want
            );
        }
    }

    #[tokio::test]
    async fn plan_trash_entries_checks_binding_then_ids() {
        let (entries, _) = library(&phone()).await;
        assert_eq!(
            plan_trash_entries(&connected(), SERIAL, Some(SERIAL), &entries, &[3, 2]).unwrap(),
            vec![vec![3, 4], vec![2]]
        );
        assert_eq!(
            plan_trash_entries(&connected(), SERIAL, Some("OTHER"), &entries, &[2]).unwrap_err(),
            WRONG_DEVICE
        );
        let other = vec![dev("OTHER", DeviceState::Device)];
        assert_eq!(
            plan_trash_entries(&other, SERIAL, Some(SERIAL), &entries, &[2]).unwrap_err(),
            WRONG_DEVICE
        );
        assert!(
            plan_trash_entries(&connected(), SERIAL, Some(SERIAL), &entries, &[2, 77]).is_err()
        );
    }

    // --- summary ------------------------------------------------------------------------

    #[tokio::test]
    async fn summary_counts_only_fully_verified_entries() {
        let (entries, items) = library(&phone()).await;
        let sel = select_entries(&entries, &[1, 2, 3]).unwrap();
        // A verified; B failed; RAW pair: cover verified, DNG failed.
        let r = report(
            vec![
                verified(1),
                failed(2, "kaputt"),
                verified(3),
                failed(4, "weg"),
            ],
            false,
        );
        let s = build_summary("E", &r, &sel, &items);
        assert_eq!(s.verified_entry_ids, vec![1]);
        assert_eq!(
            s.failed,
            vec![
                FailedItem {
                    name: "IMG_B.jpg".into(),
                    reason: "kaputt".into()
                },
                FailedItem {
                    name: "PXL_20261129_1.RAW-02.ORIGINAL.dng".into(),
                    reason: "weg".into()
                },
            ]
        );
        assert_eq!(s.export_dir, "/x/E");
        assert!(!s.cancelled);
    }

    #[tokio::test]
    async fn summary_cancelled_and_failed_after_verified() {
        let (entries, items) = library(&phone()).await;
        let sel = select_entries(&entries, &[1, 2, 3]).unwrap();
        // 1 verified then also failed → not verified; pair complete; 2 never reached.
        let r = report(
            vec![verified(1), failed(1, "doppelt"), verified(3), verified(4)],
            true,
        );
        let s = build_summary("E #2", &r, &sel, &items);
        assert_eq!(s.verified_entry_ids, vec![3]);
        assert_eq!(s.failed.len(), 1);
        assert!(s.cancelled);
        assert_eq!(s.export_id, "E #2");
    }

    #[test]
    fn summary_serializes_camel_case() {
        let s = build_summary("E", &report(vec![], false), &[], &HashMap::new());
        let v = serde_json::to_value(&s).unwrap();
        for k in [
            "exportId",
            "exportDir",
            "verifiedEntryIds",
            "failed",
            "cancelled",
            "connectionLost",
            "manifestFinalized",
        ] {
            assert!(v.get(k).is_some(), "{k}");
        }
    }

    #[test]
    fn dto_serialization() {
        let v = serde_json::to_value(vec![
            dev("a", DeviceState::Device),
            dev("b", DeviceState::Unauthorized),
            dev("c", DeviceState::Offline),
            dev("d", DeviceState::Other("recovery".into())),
        ])
        .unwrap();
        let states: Vec<_> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["state"].clone())
            .collect();
        assert_eq!(states, ["device", "unauthorized", "offline", "recovery"]);
        assert!(v[0].get("model").is_some());
        let p = serde_json::to_value(Progress {
            done: 1,
            total: 2,
            bytes_done: 3,
            bytes_total: 4,
            current: "x".into(),
        })
        .unwrap();
        assert_eq!(p["bytesDone"], 3);
        assert_eq!(p["bytesTotal"], 4);
        let lib = serde_json::to_value(Library {
            entries: vec![],
            total_count: 0,
            total_size: 5,
            transport: "adb-server",
            storage: Some(StorageInfo {
                total_bytes: 10,
                free_bytes: 4,
            }),
        })
        .unwrap();
        assert_eq!(lib["totalSize"], 5);
        assert_eq!(lib["storage"]["freeBytes"], 4);
        assert_eq!(lib["transport"], "adb-server");
        assert!(lib.get("totalCount").is_some());
    }

    #[test]
    fn unique_keys() {
        assert_eq!(unique_key("E", |_| false), "E");
        let taken = ["E", "E #2"];
        assert_eq!(unique_key("E", |k| taken.contains(&k)), "E #3");
    }

    #[test]
    fn adb_not_found_message() {
        assert_eq!(device_error(&DeviceError::AdbNotFound), ADB_NOT_FOUND);
    }

    // --- trash_export -------------------------------------------------------------------

    /// `trash_export_with` without cancel and progress.
    async fn tx<D: Device>(
        exports: &Mutex<HashMap<String, StoredExport>>,
        export_id: &str,
        devices: Result<Vec<DeviceInfo>, String>,
        current_serial: Option<&str>,
        dev_for: impl FnOnce(&str) -> Arc<D>,
    ) -> Result<TrashReport, String> {
        let cancel = AtomicBool::new(false);
        trash_export_with(
            exports,
            export_id,
            devices,
            current_serial,
            dev_for,
            &cancel,
            |_| {},
        )
        .await
    }

    /// Exports `ids` from `d` for real and stores the result under "E".
    async fn stored(
        d: &FakeDevice,
        ids: &[u64],
    ) -> (Mutex<HashMap<String, StoredExport>>, tempfile::TempDir) {
        stored_with(d, ids, &AtomicBool::new(false), |_| {}).await
    }

    /// Like `stored`, with the export's cancel flag and progress callback.
    async fn stored_with(
        d: &FakeDevice,
        ids: &[u64],
        cancel: &AtomicBool,
        on_progress: impl FnMut(Progress) + Send,
    ) -> (Mutex<HashMap<String, StoredExport>>, tempfile::TempDir) {
        let (entries, items) = library(d).await;
        let sel = select_entries(&entries, ids).unwrap();
        let members = member_items(&items, &member_ids(&sel)).unwrap();
        let day = chrono::NaiveDate::from_ymd_opt(2026, 11, 29)
            .unwrap()
            .and_hms_opt(12, 0, 0)
            .unwrap();
        let plan = plan_targets(
            &members.into_iter().map(|m| (m, day)).collect::<Vec<_>>(),
            template::DEFAULT_TEMPLATE,
        )
        .unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dir = create_export_dir(tmp.path(), Utc::now().naive_utc()).unwrap();
        let report = run_export(d, plan, &dir, cancel, on_progress).await;
        let map = HashMap::from([(
            "E".to_string(),
            StoredExport {
                serial: SERIAL.into(),
                entries: sel,
                report,
            },
        )]);
        (Mutex::new(map), tmp)
    }

    #[tokio::test]
    async fn trash_export_refuses_other_device_and_keeps_export() {
        let d = Arc::new(phone());
        let (exports, _tmp) = stored(&d, &[1, 3]).await;
        let other = Ok(vec![dev("OTHER", DeviceState::Device)]);
        let r = tx(&exports, "E", other, Some("OTHER"), |_| d.clone()).await;
        assert_eq!(r.unwrap_err(), WRONG_DEVICE);
        // Library of another device loaded while ours is connected: also refused.
        let r = tx(&exports, "E", Ok(connected()), Some("OTHER"), |_| d.clone()).await;
        assert_eq!(r.unwrap_err(), WRONG_DEVICE);
        let r = tx(&exports, "E", Err("adb weg".into()), Some(SERIAL), |_| {
            d.clone()
        })
        .await;
        assert_eq!(r.unwrap_err(), "adb weg");
        assert!(d.trashed_ids().is_empty());
        assert!(lock(&exports).contains_key("E"));
    }

    #[tokio::test]
    async fn trash_export_runs_once_on_bound_device() {
        let d = Arc::new(phone());
        let (exports, _tmp) = stored(&d, &[1, 3]).await;
        let mut bound_to = String::new();
        let r = tx(&exports, "E", Ok(connected()), Some(SERIAL), |s| {
            bound_to = s.to_string();
            d.clone()
        })
        .await
        .unwrap();
        assert_eq!(bound_to, SERIAL);
        let mut trashed = r.trashed.clone();
        trashed.sort();
        assert_eq!(trashed, vec![1, 3, 4]);
        let mut on_phone = d.trashed_ids();
        on_phone.sort();
        assert_eq!(on_phone, vec![1, 3, 4]);
        // Second call: export is gone.
        let again = tx(&exports, "E", Ok(connected()), Some(SERIAL), |_| d.clone()).await;
        assert_eq!(again.unwrap_err(), EXPORT_UNKNOWN);
        assert!(
            tx(&exports, "nope", Ok(connected()), Some(SERIAL), |_| d
                .clone())
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn cancelled_export_is_never_trashed() {
        let d = Arc::new(phone());
        let cancel = AtomicBool::new(false);
        let (exports, _tmp) = stored_with(&d, &[1, 2, 3], &cancel, |p| {
            if p.done == 1 {
                cancel.store(true, Ordering::SeqCst);
            }
        })
        .await;
        {
            let ex = lock(&exports);
            let r = &ex["E"].report;
            assert!(r.cancelled);
            // Item 1 was verified before the cancel — still must not be trashed.
            assert!(matches!(r.results[0].1, FileOutcome::Verified { .. }));
        }
        let r = tx(&exports, "E", Ok(connected()), Some(SERIAL), |_| d.clone()).await;
        assert_eq!(r.unwrap_err(), EXPORT_CANCELLED);
        assert!(d.trashed_ids().is_empty());
    }

    #[tokio::test]
    async fn trash_export_reports_not_connected_and_allows_retry() {
        let d = Arc::new(phone());
        let (exports, _tmp) = stored(&d, &[1]).await;
        let r = tx(&exports, "E", Ok(vec![]), Some(SERIAL), |_| d.clone()).await;
        assert_eq!(r.unwrap_err(), NOT_CONNECTED);
        assert!(d.trashed_ids().is_empty());
        // Plugged back in: the retry works.
        let r = tx(&exports, "E", Ok(connected()), Some(SERIAL), |_| d.clone())
            .await
            .unwrap();
        assert_eq!(r.trashed, vec![1]);
    }

    #[tokio::test]
    async fn trash_export_passes_cancel_and_progress() {
        let d = Arc::new(phone());
        let (exports, _tmp) = stored(&d, &[1, 2]).await;
        let cancel = AtomicBool::new(false);
        let mut seen = Vec::new();
        let r = trash_export_with(
            &exports,
            "E",
            Ok(connected()),
            Some(SERIAL),
            |_| d.clone(),
            &cancel,
            |p| {
                seen.push(p.done);
                // Cancel on the up-front report: the first batch must not start.
                cancel.store(true, Ordering::SeqCst);
            },
        )
        .await
        .unwrap();
        assert!(r.cancelled);
        assert!(r.trashed.is_empty());
        assert_eq!(seen, vec![0]);
        assert!(d.trashed_ids().is_empty());
    }

    #[test]
    fn trash_is_refused_while_export_runs_and_runs_one_at_a_time() {
        let st = AppState::new(PathBuf::from("/nonexistent"));
        *lock(&st.running) = Some(Running {
            export_id: "E".into(),
            cancel: Arc::new(AtomicBool::new(false)),
        });
        assert_eq!(st.begin_trash().err().unwrap(), EXPORT_RUNNING_NO_TRASH);
        *lock(&st.running) = None;

        let g = st.begin_trash().unwrap();
        assert_eq!(st.begin_trash().err().unwrap(), TRASH_RUNNING);
        st.cancel_trash();
        assert!(g.cancel.load(Ordering::SeqCst));
        drop(g);
        let g = st.begin_trash().unwrap();
        assert!(!g.cancel.load(Ordering::SeqCst));
        drop(g);
        // No trash running: cancel is a harmless no-op.
        st.cancel_trash();
    }

    fn sample(name: &str, ms: i64) -> TemplateSample {
        TemplateSample {
            name: name.into(),
            rel_dir: "DCIM/Camera/".into(),
            mime: "image/jpeg".into(),
            sort_ms: ms,
        }
    }

    #[test]
    fn template_preview_renders_samples_and_token_examples() {
        // 2023-11-14 22:13:20 UTC
        let p = template_preview_in("%Y/%B/%N", vec![sample("A.jpg", 1_700_000_000_000)], &Utc);
        assert_eq!(p.error, None);
        assert_eq!(p.paths, ["2023/November/A.jpg"]);
        let ex = |c| {
            p.tokens
                .iter()
                .find(|t| t.token == c)
                .unwrap()
                .example
                .clone()
        };
        assert_eq!(ex('H'), "22");
        assert_eq!(ex('Q'), "Kamera");
        assert_eq!(p.default_template, template::DEFAULT_TEMPLATE);
    }

    #[test]
    fn template_preview_without_samples_and_with_error() {
        let p = template_preview_in("%Y-%m-%d %H.%M.%S/%N", vec![], &Utc);
        assert_eq!(p.paths, ["2026-11-29 14.32.05/PXL_20261129_143205123.jpg"]);
        let p = template_preview_in("%Y/%x", vec![sample("A.jpg", 0)], &Utc);
        assert!(p.error.unwrap().contains("%x"));
        assert!(p.paths.is_empty());
        assert_eq!(p.tokens.len(), template::TOKENS.len());
        let many = (0..9).map(|i| sample(&format!("{i}.jpg"), 0)).collect();
        assert_eq!(template_preview_in("%N", many, &Utc).paths.len(), 5);
    }
}
