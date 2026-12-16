use crate::asset_scope;
use crate::search::SearchIndex;
use crate::state::AppState;
use crate::types::*;
use crate::vault::daily_template::DailyTemplate;
use crate::vault::operations;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, Runtime, State};
use tauri_plugin_fs::FsExt;

pub(crate) fn index_note_bg(search: Option<Arc<SearchIndex>>, path: &str) {
    if let Some(search) = search {
        if let Err(error) = search.queue_index_note(path) {
            log::error!("Failed to queue note indexing: {error}");
        }
    }
}

fn remove_note_bg(search: Option<Arc<SearchIndex>>, path: &str) {
    if let Some(search) = search {
        let p = path.to_string();
        std::thread::spawn(move || {
            if let Err(error) = search.remove_note(&p) {
                log::error!("Failed to remove note from search index: {error}");
            }
        });
    }
}

#[derive(Clone, serde::Serialize)]
struct PathMovedEvent<'a> {
    vault_path: &'a str,
    old_path: &'a str,
    new_path: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    old_raw: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    new_raw: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    old_title: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    new_title: Option<&'a str>,
}

fn emit_path_move<R: Runtime>(
    app: &AppHandle<R>,
    vault: &str,
    old: &str,
    new: &str,
    renamed: Option<&operations::RenamedNote>,
) {
    // Called before releasing note_save; watcher reconciliation takes that lock too.
    if let Err(error) = app.emit(
        "vault-path-moved",
        PathMovedEvent {
            vault_path: vault,
            old_path: old,
            new_path: new,
            old_raw: renamed.map(|note| note.old_raw.as_str()),
            new_raw: renamed.map(|note| note.new_raw.as_str()),
            old_title: renamed.map(|note| note.old_title.as_str()),
            new_title: renamed.map(|note| note.new_title.as_str()),
        },
    ) {
        log::error!("Could not notify note windows about a moved path: {error}");
    }
}

#[derive(Clone, serde::Serialize)]
struct LinksRewrittenEvent<'a> {
    vault_path: &'a str,
    path: &'a str,
    old_raw: &'a str,
    new_raw: &'a str,
    renames: &'a [operations::LinkRename],
}

// A rename also rewrites the notes that link to the renamed one. Keep their previous state in
// version history, and tell open editors so unsaved edits in such a note are not refused as a
// conflict with the disk.
fn announce_rewritten_links<R: Runtime>(
    app: &AppHandle<R>,
    vault: &str,
    links: &operations::LinkRewrite,
    max_versions: u32,
) {
    for note in &links.notes {
        let filename = Path::new(&note.path)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let (meta, _) = crate::vault::frontmatter::parse_note(&note.old_raw, &filename);
        if !meta.id.is_empty() {
            crate::history::maybe_snapshot(vault, &meta.id, &note.old_raw, max_versions);
        }
        if let Err(error) = app.emit(
            "vault-links-rewritten",
            LinksRewrittenEvent {
                vault_path: vault,
                path: &note.path,
                old_raw: &note.old_raw,
                new_raw: &note.new_raw,
                renames: &links.renames,
            },
        ) {
            log::error!("Could not notify note windows about updated links: {error}");
        }
    }
}

// ── Vault Management ──

#[cfg(test)]
mod vault_switch_tests;

#[cfg(target_os = "ios")]
use tauri_plugin_ios_vault_access::IosVaultAccessExt;

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VaultIdentity {
    path: String,
    bookmark_id: Option<String>,
}

fn validate_vault_origin(
    config: &AppConfig,
    expected: Option<&VaultIdentity>,
) -> Result<(), String> {
    if let Some(expected) = expected {
        if config.active_vault.as_deref() != Some(expected.path.as_str())
            || config.active_bookmark_id != expected.bookmark_id
        {
            return Err("The active vault changed. Reopen the vault menu before switching.".into());
        }
    }
    Ok(())
}

fn validate_vault_path(path: &str) -> Result<(), String> {
    if !Path::new(path).is_absolute() {
        return Err("Choose an absolute vault folder path.".into());
    }
    Ok(())
}

fn validate_saved_vault(config: &AppConfig, path: &str) -> Result<(), String> {
    if !config
        .vaults
        .iter()
        .any(|vault| vault.bookmark_id.is_none() && vault.path == path)
    {
        return Err("This vault is no longer in the saved list. Reopen the vault menu.".into());
    }
    if !Path::new(path).is_dir() {
        return Err("This vault folder is unavailable. Reconnect its storage or choose it again; it was not recreated.".into());
    }
    // An unmounted drive can leave an empty mount-point directory behind. Saved
    // vaults were already initialized; do not silently initialize that placeholder.
    if !Path::new(path).join(".helixnotes/config.json").is_file() {
        return Err("This saved vault's metadata is unavailable. Reconnect its storage or explicitly choose the folder again.".into());
    }
    Ok(())
}

fn open_vault_path(
    app: AppHandle,
    state: &State<'_, AppState>,
    path: String,
    external: Option<(String, String)>,
) -> Result<(std::sync::Arc<SearchIndex>, AppConfig), String> {
    validate_vault_path(&path)?;
    operations::ensure_vault_structure(&path)?;

    // Stage the search index and watcher before replacing the active runtime.
    let search = state.search_index_for_vault(&path)?;

    asset_scope::allow_vault_assets(&app, Path::new(&path))?;
    state.ensure_vault_watcher(&app, &path)?;

    // Update config. External vaults use the bookmark as their stable identity;
    // the resolved path is refreshed whenever the vault opens.
    let mut search_slot = state.search_index.lock().map_err(|e| e.to_string())?;
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    let mut next = config.clone();
    let active_bookmark_id = external
        .as_ref()
        .map(|(bookmark_id, _)| bookmark_id.clone());
    if let Some((bookmark_id, name)) = external {
        if let Some(vault) = next
            .vaults
            .iter_mut()
            .find(|vault| vault.bookmark_id.as_deref() == Some(bookmark_id.as_str()))
        {
            vault.path.clone_from(&path);
            vault.name = name;
        } else {
            next.vaults.push(VaultConfig {
                path: path.clone(),
                name,
                bookmark_id: Some(bookmark_id),
                ..Default::default()
            });
        }
    } else if !next
        .vaults
        .iter()
        .any(|vault| vault.bookmark_id.is_none() && vault.path == path)
    {
        let name = std::path::Path::new(&path)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        next.vaults.push(VaultConfig {
            path: path.clone(),
            name,
            ..Default::default()
        });
    }
    next.active_vault = Some(path);
    next.active_bookmark_id = active_bookmark_id;
    if let Err(error) = save_app_config(&next) {
        drop(config);
        drop(search_slot);
        let _ = state.retain_vault_watchers();
        return Err(error);
    }
    let old_search = search_slot.replace(search.clone());
    *config = next.clone();
    drop(config);
    drop(search_slot);
    // Once configuration is committed, cleanup failures must not report activation
    // failure and strand the frontend on the previous vault.
    if let Err(error) = state.retain_vault_watchers() {
        log::error!("Could not clean up vault watchers after activation: {error}");
    }
    drop(old_search);

    Ok((search, next))
}

#[tauri::command]
pub async fn open_vault(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    require_existing: Option<bool>,
    expected: Option<VaultIdentity>,
) -> Result<AppConfig, String> {
    let _transition = state.vault_transition.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        validate_vault_path(&path)?;
        {
            let config = state.config.lock().map_err(|error| error.to_string())?;
            validate_vault_origin(&config, expected.as_ref())?;
            if require_existing.unwrap_or(false) {
                validate_saved_vault(&config, &path)?;
            }
        }
        let (search, config) = open_vault_path(app.clone(), &state, path.clone(), None)?;
        #[cfg(target_os = "ios")]
        if let Err(error) = app.ios_vault_access().release_active() {
            log::error!("Could not release previous vault scope after activation: {error}");
        }
        if let Err(error) = search.queue_vault_refresh(&path) {
            log::error!("Failed to queue opened vault search refresh: {error}");
        }
        Ok(config)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn choose_external_vault(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<AppConfig>, String> {
    let _transition = state.vault_transition.lock().await;
    #[cfg(target_os = "ios")]
    {
        let picker_app = app.clone();
        let selection = tauri::async_runtime::spawn_blocking(move || {
            picker_app.ios_vault_access().choose_folder()
        })
        .await
        .map_err(|error| error.to_string())??;
        if selection.cancelled {
            return Ok(None);
        }
        let result = selection;
        tauri::async_runtime::spawn_blocking(move || {
            let state = app.state::<AppState>();
            let bookmark_was_registered = state
                .config
                .lock()
                .map_err(|error| error.to_string())?
                .vaults
                .iter()
                .any(|vault| vault.bookmark_id.as_deref() == Some(result.bookmark_id.as_str()));
            let (search, config) = match open_vault_path(
                app.clone(),
                &state,
                result.path.clone(),
                Some((result.bookmark_id.clone(), result.name.clone())),
            ) {
                Ok(opened) => opened,
                Err(error) => {
                    let rollback = if bookmark_was_registered {
                        app.ios_vault_access().rollback_staged()
                    } else {
                        app.ios_vault_access().forget_bookmark(&result.bookmark_id)
                    };
                    return Err(match rollback {
                        Ok(()) => error,
                        Err(rollback_error) => {
                            format!("{error} Bookmark rollback also failed: {rollback_error}")
                        }
                    });
                }
            };
            if let Err(error) = app.ios_vault_access().commit_staged() {
                log::error!("Could not finalize vault scope after activation: {error}");
            }
            if let Err(error) = search.queue_vault_refresh(&result.path) {
                log::error!("Failed to queue opened vault search refresh: {error}");
            }
            Ok(Some(config))
        })
        .await
        .map_err(|error| error.to_string())?
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = (&app, &state);
        Err("Files folders are only available on iOS.".to_string())
    }
}

#[tauri::command]
pub async fn restore_external_vault(
    app: AppHandle,
    state: State<'_, AppState>,
    bookmark_id: String,
    expected: Option<VaultIdentity>,
) -> Result<AppConfig, String> {
    let _transition = state.vault_transition.lock().await;
    {
        let config = state.config.lock().map_err(|error| error.to_string())?;
        validate_vault_origin(&config, expected.as_ref())?;
        if !config
            .vaults
            .iter()
            .any(|vault| vault.bookmark_id.as_deref() == Some(bookmark_id.as_str()))
        {
            return Err("This vault is no longer in the saved list. Reopen the vault menu.".into());
        }
    }
    #[cfg(target_os = "ios")]
    {
        let resolver_app = app.clone();
        let selection = tauri::async_runtime::spawn_blocking(move || {
            resolver_app.ios_vault_access().resolve_folder(&bookmark_id)
        })
        .await
        .map_err(|error| error.to_string())??;
        let result = selection;
        tauri::async_runtime::spawn_blocking(move || {
            let state = app.state::<AppState>();
            let (search, config) = match open_vault_path(
                app.clone(),
                &state,
                result.path.clone(),
                Some((result.bookmark_id.clone(), result.name.clone())),
            ) {
                Ok(opened) => opened,
                Err(error) => {
                    return Err(match app.ios_vault_access().rollback_staged() {
                        Ok(()) => error,
                        Err(rollback_error) => {
                            format!("{error} Bookmark rollback also failed: {rollback_error}")
                        }
                    });
                }
            };
            if let Err(error) = app.ios_vault_access().commit_staged() {
                log::error!("Could not finalize vault scope after activation: {error}");
            }
            if let Err(error) = search.queue_vault_refresh(&result.path) {
                log::error!("Failed to queue opened vault search refresh: {error}");
            }
            Ok(config)
        })
        .await
        .map_err(|error| error.to_string())?
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = (&app, &state, &bookmark_id);
        Err("Files folders are only available on iOS.".to_string())
    }
}

#[tauri::command]
pub async fn remove_vault(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    bookmark_id: Option<String>,
) -> Result<(), String> {
    let _transition = state.vault_transition.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let config_path = app_config_path()?;
        remove_vault_path(&app, &state, path, bookmark_id, &config_path)
    })
    .await
    .map_err(|error| error.to_string())?
}

fn remove_vault_path<R: Runtime>(
    app: &AppHandle<R>,
    state: &AppState,
    path: String,
    bookmark_id: Option<String>,
    config_path: &Path,
) -> Result<(), String> {
    let find = |config: &AppConfig| {
        config
            .vaults
            .iter()
            .find(|vault| match bookmark_id.as_deref() {
                Some(bookmark_id) => vault.bookmark_id.as_deref() == Some(bookmark_id),
                None => vault.bookmark_id.is_none() && vault.path == path,
            })
            .cloned()
    };
    // Asking a window for its address waits for the main thread, and the main thread may be
    // waiting for the locks taken below. Check the windows before holding any of them.
    #[cfg(desktop)]
    {
        // Only a bookmarked vault needs the list to learn its path.
        let listed = match bookmark_id {
            Some(_) => find(&*state.config.lock().map_err(|error| error.to_string())?)
                .map(|vault| vault.path),
            None => Some(path.clone()),
        };
        if let Some(vault_path) = listed {
            AppState::ensure_no_detached_windows(app, &vault_path)?;
        }
    }
    let mut search_slot = state
        .search_index
        .lock()
        .map_err(|error| error.to_string())?;
    let mut config = state.config.lock().map_err(|error| error.to_string())?;
    let target = find(&config).map(|vault| {
        let is_active = if let Some(bookmark_id) = vault.bookmark_id.as_deref() {
            config.active_bookmark_id.as_deref() == Some(bookmark_id)
        } else {
            config.active_bookmark_id.is_none()
                && config.active_vault.as_deref() == Some(vault.path.as_str())
        };
        (vault.path.clone(), vault.bookmark_id.clone(), is_active)
    });

    let Some((target_path, target_bookmark, is_active)) = target else {
        return Ok(());
    };
    let old = config.clone();
    let mut next = old.clone();
    if let Some(id) = target_bookmark.as_deref() {
        next.vaults
            .retain(|vault| vault.bookmark_id.as_deref() != Some(id));
    } else {
        next.vaults
            .retain(|vault| vault.bookmark_id.is_some() || vault.path != target_path);
    }
    if is_active {
        next.active_vault = None;
        next.active_bookmark_id = None;
    }
    save_app_config_to(&next, config_path)?;

    #[cfg(target_os = "ios")]
    if let Some(id) = target_bookmark.as_deref() {
        if let Err(error) = app.ios_vault_access().forget_bookmark(id) {
            return match save_app_config_to(&old, config_path) {
                Ok(()) => Err(error),
                Err(rollback_error) => Err(format!(
                    "{error} Configuration rollback also failed: {rollback_error}"
                )),
            };
        }
    }
    #[cfg(not(target_os = "ios"))]
    let _ = (app, &target_bookmark);

    let old_search = if is_active { search_slot.take() } else { None };
    *config = next;
    drop(config);
    drop(search_slot);
    state.retain_vault_watchers()?;
    drop(old_search);

    Ok(())
}

#[tauri::command]
pub fn get_app_config(state: State<'_, AppState>) -> Result<AppConfig, String> {
    let config = state.config.lock().map_err(|e| e.to_string())?;
    Ok(config.clone())
}

#[tauri::command]
pub fn get_pending_open_file(
    state: State<'_, AppState>,
) -> Result<Option<crate::state::PendingOpenFile>, String> {
    state.peek_pending_open_file()
}

#[tauri::command]
pub fn ack_pending_open_file(state: State<'_, AppState>, id: u64) -> Result<(), String> {
    if !state.ack_pending_open_file(id)? {
        return Err("File-open request is no longer pending".to_string());
    }
    Ok(())
}

#[cfg(desktop)]
#[tauri::command]
pub fn cancel_window_close(state: State<'_, AppState>) {
    state
        .quitting
        .store(false, std::sync::atomic::Ordering::Relaxed);
}

/// Finish a desktop close request only after the frontend has flushed its editor.
#[cfg(desktop)]
#[tauri::command]
pub fn complete_window_close<R: Runtime>(
    window: tauri::Window<R>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    if crate::mcp::McpRuntime::editing(window.app_handle()) {
        return Err("An MCP edit is still running. Wait for it to finish before closing.".into());
    }
    if state.should_hide_to_tray(
        window.label(),
        window.app_handle().tray_by_id("helixnotes").is_some(),
    )? {
        return window.hide().map_err(|error| error.to_string());
    }
    window.destroy().map_err(|error| error.to_string())
}

#[tauri::command]
pub fn set_language<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    language: String,
) -> Result<(), String> {
    if language != "system" && !crate::i18n::supported_languages().contains(&language) {
        return Err("Unsupported interface language".to_string());
    }
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    let previous = std::mem::replace(&mut config.language, language.clone());
    if let Err(error) = save_app_config(&config) {
        config.language = previous;
        return Err(error);
    }
    drop(config);
    #[cfg(desktop)]
    if let Some(tray) = app.tray_by_id("helixnotes") {
        match crate::localized_tray_menu(&app, &language) {
            Ok(menu) => {
                let _ = tray.set_menu(Some(menu));
            }
            Err(error) => log::error!("Could not update tray language: {error}"),
        }
    }
    // Detached note windows share this device's language, without touching vault state.
    let _ = app.emit("language-changed", &language);
    Ok(())
}

#[tauri::command]
pub fn set_theme(state: State<'_, AppState>, theme: String) -> Result<(), String> {
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    config.theme = theme;
    save_app_config(&config)?;
    Ok(())
}

#[tauri::command]
pub fn set_system_themes(
    state: State<'_, AppState>,
    light: String,
    dark: String,
) -> Result<(), String> {
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    config.system_light_theme = light;
    config.system_dark_theme = dark;
    save_app_config(&config)?;
    Ok(())
}

#[tauri::command]
pub fn set_accent_color(state: State<'_, AppState>, color: String) -> Result<(), String> {
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    config.accent_color = Some(color);
    save_app_config(&config)?;
    Ok(())
}

#[tauri::command]
pub fn save_custom_theme(
    state: State<'_, AppState>,
    theme: crate::types::CustomTheme,
) -> Result<(), String> {
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    if let Some(pos) = config.custom_themes.iter().position(|t| t.id == theme.id) {
        config.custom_themes[pos] = theme;
    } else {
        config.custom_themes.push(theme);
    }
    save_app_config(&config)?;
    Ok(())
}

#[tauri::command]
pub fn delete_custom_theme(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    clear_custom_theme_references(&mut config, &id);
    save_app_config(&config)?;
    Ok(())
}

fn clear_custom_theme_references(config: &mut AppConfig, id: &str) {
    config.custom_themes.retain(|t| t.id != id);
    if config.theme == id {
        config.theme = "system".to_string();
    }
    if config.system_light_theme == id {
        config.system_light_theme = "light".to_string();
    }
    if config.system_dark_theme == id {
        config.system_dark_theme = "dark".to_string();
    }
}

#[cfg(test)]
mod custom_theme_reference_tests {
    use super::*;

    #[test]
    fn deleting_custom_theme_resets_system_pair_references() {
        let mut config = AppConfig {
            theme: "custom-work".to_string(),
            system_light_theme: "custom-work".to_string(),
            system_dark_theme: "custom-work".to_string(),
            ..Default::default()
        };

        clear_custom_theme_references(&mut config, "custom-work");

        assert_eq!(config.theme, "system");
        assert_eq!(config.system_light_theme, "light");
        assert_eq!(config.system_dark_theme, "dark");
    }
}

#[tauri::command]
pub fn export_custom_theme(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    path: String,
) -> Result<(), String> {
    let config = state.config.lock().map_err(|e| e.to_string())?;
    let theme = config
        .custom_themes
        .iter()
        .find(|t| t.id == id)
        .ok_or_else(|| "Theme not found".to_string())?;
    let export = serde_json::json!({ "version": 1, "themes": [theme] });
    let data = serde_json::to_string_pretty(&export).map_err(|e| e.to_string())?;
    ensure_scoped_path(&app, Path::new(&path))?;
    std::fs::write(&path, data).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn import_custom_themes(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<Vec<crate::types::CustomTheme>, String> {
    ensure_scoped_path(&app, Path::new(&path))?;
    let data = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let parsed: serde_json::Value = serde_json::from_str(&data).map_err(|e| e.to_string())?;
    let themes: Vec<crate::types::CustomTheme> =
        serde_json::from_value(parsed["themes"].clone())
            .map_err(|e| format!("Invalid theme file: {}", e))?;
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    for theme in &themes {
        if let Some(pos) = config.custom_themes.iter().position(|t| t.id == theme.id) {
            config.custom_themes[pos] = theme.clone();
        } else {
            config.custom_themes.push(theme.clone());
        }
    }
    save_app_config(&config)?;
    Ok(themes)
}

#[tauri::command]
pub fn set_font_size(
    app: AppHandle,
    state: State<'_, AppState>,
    size: u32,
    preferred: Option<bool>,
) -> Result<(), String> {
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    config.font_size = Some(size);
    // Only a choice made in Appearance becomes the size that resetting the zoom returns to.
    if preferred == Some(true) {
        config.preferred_font_size = Some(size);
    }
    save_app_config(&config)?;
    drop(config);

    use tauri::Emitter;
    app.emit("editor-font-size-changed", size)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_scroll_to_change_font_size(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), String> {
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    config.scroll_to_change_font_size = enabled;
    save_app_config(&config)?;
    drop(config);

    use tauri::Emitter;
    app.emit("scroll-to-change-font-size-changed", enabled)
        .map_err(|e| e.to_string())
}

/// Toggle WebKitGTK's built-in animated smooth scrolling for one webview.
/// Other platforms follow their system scrolling settings and have no toggle.
#[cfg(target_os = "linux")]
fn set_webkit_smooth_scrolling(platform: tauri::webview::PlatformWebview, enabled: bool) {
    use webkit2gtk::{SettingsExt, WebViewExt};

    if let Some(settings) = platform.inner().settings() {
        settings.set_enable_smooth_scrolling(enabled);
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn apply_smooth_scrolling<R: tauri::Runtime>(
    webview: &tauri::Webview<R>,
    enabled: bool,
) {
    let _ = webview.with_webview(move |platform| set_webkit_smooth_scrolling(platform, enabled));
}

#[tauri::command]
pub fn set_smooth_scrolling(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), String> {
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    config.smooth_scrolling = enabled;
    save_app_config(&config)?;
    drop(config);

    #[cfg(target_os = "linux")]
    for window in app.webview_windows().values() {
        apply_smooth_scrolling(window.as_ref(), enabled);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (&app, enabled);

    app.emit("smooth-scrolling-changed", enabled)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_task_due_notifications(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), String> {
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    config.task_due_notifications = enabled;
    save_app_config(&config)?;
    drop(config);

    use tauri::Emitter;
    app.emit("task-due-notifications-changed", enabled)
        .map_err(|e| e.to_string())
}

fn is_valid_task_overdue_notification_time(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 5
        && bytes[2] == b':'
        && bytes[..2].iter().all(u8::is_ascii_digit)
        && bytes[3..].iter().all(u8::is_ascii_digit)
        && value[..2].parse::<u8>().is_ok_and(|hour| hour < 24)
        && value[3..].parse::<u8>().is_ok_and(|minute| minute < 60)
}

#[derive(Clone, serde::Serialize)]
struct TaskOverdueNotificationSettings {
    enabled: bool,
    time: String,
}

#[tauri::command]
pub fn set_task_overdue_notifications(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
    time: String,
) -> Result<(), String> {
    if !is_valid_task_overdue_notification_time(&time) {
        return Err("Invalid notification time".to_string());
    }
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    config.task_overdue_notifications = enabled;
    config.task_overdue_notification_time = time.clone();
    save_app_config(&config)?;
    drop(config);

    app.emit(
        "task-overdue-notifications-changed",
        TaskOverdueNotificationSettings { enabled, time },
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_toolbar_layout(
    app: AppHandle,
    state: State<'_, AppState>,
    layout: Option<ToolbarLayout>,
) -> Result<(), String> {
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    let previous = std::mem::replace(&mut config.toolbar_layout, layout);
    if let Err(error) = save_app_config(&config) {
        config.toolbar_layout = previous;
        return Err(error);
    }

    use tauri::Emitter;
    app.emit("toolbar-layout-changed", &config.toolbar_layout)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn set_font_family(state: State<'_, AppState>, family: String) -> Result<(), String> {
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    config.font_family = Some(family);
    save_app_config(&config)?;
    Ok(())
}

#[tauri::command]
pub fn set_line_height(state: State<'_, AppState>, height: f64) -> Result<(), String> {
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    config.line_height = Some(height);
    save_app_config(&config)?;
    Ok(())
}

#[tauri::command]
pub fn set_ui_scale(app: AppHandle, state: State<'_, AppState>, scale: f64) -> Result<(), String> {
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    config.ui_scale = Some(scale);
    save_app_config(&config)?;
    drop(config);

    use tauri::Emitter;
    app.emit("ui-scale-changed", scale)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn set_content_width(state: State<'_, AppState>, width: Option<u32>) -> Result<(), String> {
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    config.content_width = width;
    save_app_config(&config)?;
    Ok(())
}

// ── Notebooks ──

#[tauri::command]
pub async fn get_notebooks(state: State<'_, AppState>) -> Result<Vec<NotebookEntry>, String> {
    let vault_path = state
        .config
        .lock()
        .map_err(|error| error.to_string())?
        .active_vault
        .clone()
        .ok_or("No active vault")?;
    tauri::async_runtime::spawn_blocking(move || operations::scan_notebooks(&vault_path))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn count_root_notes(state: State<'_, AppState>) -> Result<usize, String> {
    let vault_path = state
        .config
        .lock()
        .map_err(|error| error.to_string())?
        .active_vault
        .clone()
        .ok_or("No active vault")?;
    tauri::async_runtime::spawn_blocking(move || operations::count_root_notes(&vault_path))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn create_notebook(
    state: State<'_, AppState>,
    vault_path: String,
    parent_relative: Option<String>,
    name: String,
) -> Result<NotebookEntry, String> {
    state.validate_vault(&vault_path)?;
    let _write_guard = state.note_save.lock().await;
    operations::create_notebook(&vault_path, parent_relative.as_deref(), &name)
}

#[tauri::command]
pub async fn rename_notebook<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    vault_path: String,
    path: String,
    new_name: String,
) -> Result<String, String> {
    let search = state.vault_snapshot(&vault_path)?;
    let max_versions = state
        .config
        .lock()
        .map_err(|error| error.to_string())?
        .max_versions_per_note;
    let _write_guard = state.note_save.lock().await;
    let (renamed, links) = operations::rename_notebook(&vault_path, &path, &new_name)?;
    emit_path_move(&app, &vault_path, &path, &renamed, None);
    announce_rewritten_links(&app, &vault_path, &links, max_versions);
    if let Some(search) = search {
        if let Err(error) = search.queue_vault_refresh(&vault_path) {
            log::error!("Failed to queue renamed notebook search refresh: {error}");
        }
    }
    Ok(renamed)
}

#[tauri::command]
pub async fn move_notebook<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    vault_path: String,
    notebook_path: String,
    dest_parent: String,
) -> Result<String, String> {
    let search = state.vault_snapshot(&vault_path)?;
    let max_versions = state
        .config
        .lock()
        .map_err(|error| error.to_string())?
        .max_versions_per_note;
    let _write_guard = state.note_save.lock().await;
    let vault_path = vault_path.as_str();

    let (new_full_path, links) =
        operations::move_notebook(vault_path, &notebook_path, &dest_parent)?;
    emit_path_move(&app, vault_path, &notebook_path, &new_full_path, None);
    announce_rewritten_links(&app, vault_path, &links, max_versions);

    // Reconcile renamed paths without blocking the move on a full rebuild.
    if let Some(search) = search {
        if let Err(error) = search.queue_vault_refresh(vault_path) {
            log::error!("Failed to queue moved notebook search refresh: {error}");
        }
    }

    Ok(new_full_path)
}

#[tauri::command]
pub async fn delete_notebook(
    state: State<'_, AppState>,
    vault_path: String,
    path: String,
) -> Result<(), String> {
    let search = state.vault_snapshot(&vault_path)?;
    let _write_guard = state.note_save.lock().await;
    operations::delete_notebook(&vault_path, &path)?;
    if let Some(search) = search {
        if let Err(error) = search.queue_vault_refresh(&vault_path) {
            log::error!("Failed to queue deleted notebook search refresh: {error}");
        }
    }
    Ok(())
}

// ── Notes ──

#[tauri::command]
pub async fn get_notes(
    state: State<'_, AppState>,
    notebook_path: Option<String>,
) -> Result<Vec<NoteEntry>, String> {
    let vault_path = state
        .config
        .lock()
        .map_err(|error| error.to_string())?
        .active_vault
        .clone()
        .ok_or("No active vault")?;
    let inline_tag_cache = state.inline_tag_cache.clone();
    tauri::async_runtime::spawn_blocking(move || {
        operations::scan_notes_cached(&vault_path, notebook_path.as_deref(), &inline_tag_cache)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn read_note<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    vault_path: String,
    path: String,
) -> Result<NoteContent, String> {
    state.validate_vault(&vault_path)?;
    tauri::async_runtime::spawn_blocking(move || {
        let vault = std::fs::canonicalize(&vault_path).map_err(|error| error.to_string())?;
        let target = std::fs::canonicalize(&path).map_err(|error| error.to_string())?;
        if target.starts_with(vault) {
            // Keep vault/trash validation, even if app metadata was explicitly selected.
            return operations::read_note(&vault_path, &path);
        }
        // OS file-open requests, dialogs and drops grant this scope. Never grant it here.
        ensure_scoped_path(&app, &target)?;
        if !target.is_file()
            || target.extension().and_then(|extension| extension.to_str()) != Some("md")
        {
            return Err("Note path must point to a Markdown file".to_string());
        }
        operations::read_note_content(&target, &path)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn save_note(
    state: State<'_, AppState>,
    vault_path: String,
    path: String,
    meta: NoteMeta,
    body: String,
    expected_raw: String,
) -> Result<NoteContent, String> {
    let search = state.vault_snapshot(&vault_path)?;
    let max_versions = state
        .config
        .lock()
        .map_err(|error| error.to_string())?
        .max_versions_per_note;
    // Capture the origin before queueing. Waiting must not retarget the write
    // when the main window switches vaults or the calling window closes.
    let save_guard = state.note_save.clone().lock_owned().await;
    let inline_tag_cache = state.inline_tag_cache.clone();

    tauri::async_runtime::spawn_blocking(move || {
        // Keep ordering even if the calling window closes while its save runs.
        let _save_guard = save_guard;
        commit_note(
            search,
            &vault_path,
            &path,
            &meta,
            &body,
            &expected_raw,
            max_versions,
        )?;
        let content = operations::read_vault_note(&vault_path, &path)?;
        inline_tag_cache.insert(std::path::Path::new(&path), content.inline_tags.clone());
        Ok(content)
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Shared commit path for the editor and authenticated MCP writes. The caller owns note_save.
#[allow(clippy::too_many_arguments)]
pub(crate) fn commit_note(
    search: Option<Arc<SearchIndex>>,
    vault: &str,
    path: &str,
    meta: &NoteMeta,
    body: &str,
    expected_raw: &str,
    max_versions: u32,
) -> Result<bool, String> {
    let reconciled;
    let body = match operations::read_vault_note(vault, path) {
        Ok(existing) if existing.raw == expected_raw => {
            let now = chrono::Local::now();
            reconciled =
                reconcile_recurring_tasks(&existing.content, body, now.date_naive(), now.time());
            &reconciled
        }
        _ => body,
    };
    if let Some(saved) = operations::save_note(vault, path, meta, body, expected_raw)? {
        crate::history::maybe_snapshot(vault, &saved.id, &saved.previous_raw, max_versions);
        index_note_bg(search, path);
        Ok(true)
    } else {
        Ok(false)
    }
}

#[tauri::command]
pub async fn import_note<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    vault_path: String,
    source_path: String,
    notebook_relative: Option<String>,
    expected_raw: String,
    references: Vec<operations::ExternalNoteReference>,
) -> Result<NoteContent, String> {
    let search = state.vault_snapshot(&vault_path)?;
    let maintenance = state.vault_maintenance.clone().lock_owned().await;
    let writes = state.note_save.clone().lock_owned().await;
    tauri::async_runtime::spawn_blocking(move || {
        let (_maintenance, _writes) = (maintenance, writes);
        let source_root = asset_scope::external_note_root(&app, Path::new(&source_path))?;
        let note = operations::import_note(
            &vault_path,
            &source_path,
            &source_root,
            notebook_relative.as_deref(),
            &expected_raw,
            references,
            |path| ensure_scoped_path(&app, path),
        )?;
        index_note_bg(search, &note.path);
        let event = crate::vault::watcher::changed_entry(
            PathBuf::from(&note.path),
            "create",
            Path::new(&vault_path),
        );
        let _ = app.emit("file-changed", event);
        Ok(note)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn duplicate_note(
    state: State<'_, AppState>,
    vault_path: String,
    path: String,
) -> Result<crate::types::NoteEntry, String> {
    let search = state.vault_snapshot(&vault_path)?;
    let _write_guard = state.note_save.lock().await;
    let entry = operations::duplicate_note(&path, &vault_path)?;
    index_note_bg(search, &entry.path);
    Ok(entry)
}

#[tauri::command]
pub async fn create_note(
    state: State<'_, AppState>,
    vault_path: String,
    notebook_relative: Option<String>,
    title: String,
) -> Result<NoteEntry, String> {
    let search = state.vault_snapshot(&vault_path)?;
    let _write_guard = state.note_save.lock().await;
    let entry = operations::create_note(&vault_path, notebook_relative.as_deref(), &title)?;

    // Index new note (background to avoid blocking on FUSE fsync)
    index_note_bg(search, &entry.path);

    Ok(entry)
}

#[tauri::command]
pub async fn create_daily_note(
    state: State<'_, AppState>,
    vault_path: String,
    date: Option<String>,
) -> Result<NoteEntry, String> {
    let search = state.vault_snapshot(&vault_path)?;
    let title_format = state
        .config
        .lock()
        .map_err(|error| error.to_string())?
        .daily_title_format
        .clone();
    let write_guard = state.note_save.clone().lock_owned().await;
    let entry = tauri::async_runtime::spawn_blocking(move || {
        let _write_guard = write_guard;
        operations::create_daily_note(&vault_path, date.as_deref(), &title_format)
    })
    .await
    .map_err(|e| e.to_string())??;

    index_note_bg(search, &entry.path);

    Ok(entry)
}

#[tauri::command]
pub async fn get_daily_note_template(
    state: State<'_, AppState>,
    vault_path: String,
) -> Result<DailyTemplate, String> {
    state.validate_vault(&vault_path)?;
    let guard = state.note_save.clone().lock_owned().await;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        crate::vault::daily_template::read(&vault_path).map(DailyTemplate::from_raw)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn set_daily_note_template(
    state: State<'_, AppState>,
    vault_path: String,
    template: Option<String>,
    expected_template: Option<String>,
) -> Result<DailyTemplate, String> {
    let guard = state.note_save.clone().lock_owned().await;
    state.validate_vault(&vault_path)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        crate::vault::daily_template::set(
            &vault_path,
            template.as_deref(),
            expected_template.as_deref(),
        )
        .map(DailyTemplate::from_raw)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn import_daily_note_template<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    vault_path: String,
    title: String,
    expected_template: Option<String>,
) -> Result<Option<DailyTemplate>, String> {
    state.validate_vault(&vault_path)?;
    // Pick inside this command: callers cannot nominate an arbitrary external path.
    // Do not hold the note-save lock while a user is choosing a file.
    let text = tauri::async_runtime::spawn_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        let Some(source) = app
            .dialog()
            .file()
            .set_title(title)
            .add_filter("Markdown", &["md"])
            .blocking_pick_file()
        else {
            return Ok::<_, String>(None);
        };
        let mut options = tauri_plugin_fs::OpenOptions::new();
        options.read(true);
        let file = app.fs().open(source, options).map_err(|e| e.to_string())?;
        crate::vault::daily_template::read_from(file).map(Some)
    })
    .await
    .map_err(|e| e.to_string())??;
    let Some(text) = text else {
        return Ok(None);
    };
    let guard = state.note_save.clone().lock_owned().await;
    state.validate_vault(&vault_path)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        crate::vault::daily_template::set(&vault_path, Some(&text), expected_template.as_deref())
            .map(|raw| Some(DailyTemplate::from_raw(raw)))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn rename_note<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    vault_path: String,
    path: String,
    new_title: String,
) -> Result<String, String> {
    let search = state.vault_snapshot(&vault_path)?;
    let max_versions = state
        .config
        .lock()
        .map_err(|error| error.to_string())?
        .max_versions_per_note;
    let _write_guard = state.note_save.lock().await;
    let renamed = operations::rename_note(&path, &new_title, &vault_path)?;
    emit_path_move(&app, &vault_path, &path, &renamed.path, Some(&renamed));
    announce_rewritten_links(&app, &vault_path, &renamed.links, max_versions);
    if let Some(search) = search {
        if let Err(error) = search.queue_vault_refresh(&vault_path) {
            log::error!("Failed to queue renamed note search refresh: {error}");
        }
    }
    Ok(renamed.path)
}

#[tauri::command]
pub async fn delete_note(
    state: State<'_, AppState>,
    vault_path: String,
    path: String,
) -> Result<(), String> {
    let search = state.vault_snapshot(&vault_path)?;
    let _write_guard = state.note_save.lock().await;
    operations::delete_note(&vault_path, &path)?;

    // Remove from index (background to avoid blocking on FUSE fsync)
    remove_note_bg(search, &path);

    Ok(())
}

#[tauri::command]
pub async fn move_note<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    vault_path: String,
    note_path: String,
    dest_notebook: String,
) -> Result<String, String> {
    let search = state.vault_snapshot(&vault_path)?;
    let max_versions = state
        .config
        .lock()
        .map_err(|error| error.to_string())?
        .max_versions_per_note;
    let _write_guard = state.note_save.lock().await;
    let vault_path = vault_path.as_str();

    let (new_full_path, links) = operations::move_note(vault_path, &note_path, &dest_notebook)?;
    emit_path_move(&app, vault_path, &note_path, &new_full_path, None);
    announce_rewritten_links(&app, vault_path, &links, max_versions);

    index_note_bg(search.clone(), &note_path);
    index_note_bg(search.clone(), &new_full_path);
    for note in &links.notes {
        index_note_bg(search.clone(), &note.path);
    }

    Ok(new_full_path)
}

// ── Tags ──

#[tauri::command]
pub async fn get_all_tags(state: State<'_, AppState>) -> Result<Vec<(String, usize)>, String> {
    let vault_path = state
        .config
        .lock()
        .map_err(|error| error.to_string())?
        .active_vault
        .clone()
        .ok_or("No active vault")?;
    let inline_tag_cache = state.inline_tag_cache.clone();
    tauri::async_runtime::spawn_blocking(move || {
        operations::get_all_tags_cached(&vault_path, &inline_tag_cache)
    })
    .await
    .map_err(|error| error.to_string())?
}

// ── Wiki-links ──

#[tauri::command]
pub async fn get_all_note_titles(
    state: State<'_, AppState>,
    vault_path: String,
) -> Result<Vec<NoteTitleEntry>, String> {
    state.validate_vault(&vault_path)?;
    tauri::async_runtime::spawn_blocking(move || scan_all_note_titles(&vault_path))
        .await
        .map_err(|error| error.to_string())?
}

fn scan_all_note_titles(vault_path: &str) -> Result<Vec<NoteTitleEntry>, String> {
    use rayon::prelude::*;

    let vault = std::path::Path::new(vault_path);
    let hn_dir = operations::helixnotes_dir(vault_path);

    let paths: Vec<PathBuf> = walkdir::WalkDir::new(vault)
        .into_iter()
        // Cross-platform exclusion (string "/.helixnotes/" checks miss Windows
        // backslash paths, which leaked .helixnotes/history snapshots in as dupes).
        .filter_entry(|e| {
            e.depth() == 0 || (!operations::is_hidden(e.path()) && !e.path().starts_with(&hn_dir))
        })
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.path().is_file() && e.path().extension().and_then(|x| x.to_str()) == Some("md")
        })
        .map(|e| e.into_path())
        .collect();

    // Only the frontmatter is needed, so read the note head in parallel instead of whole files.
    Ok(paths
        .par_iter()
        .map(|path| {
            // Read frontmatter title, fallback to filename
            let title = operations::read_note_head(path)
                .ok()
                .and_then(|head| crate::vault::frontmatter::extract_title(&head))
                .unwrap_or_else(|| {
                    path.file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string()
                });

            // Store vault-relative path with forward slashes for cross-platform portability.
            // Absolute paths (e.g. C:\Users\...) break when the vault is synced to another device.
            let rel = path
                .strip_prefix(vault)
                .map(|r| r.to_string_lossy().replace('\\', "/").to_string())
                .unwrap_or_else(|_| path.to_string_lossy().to_string());

            NoteTitleEntry { title, path: rel }
        })
        .collect())
}

#[tauri::command]
pub async fn get_note_switcher_titles(
    state: State<'_, AppState>,
    recent_paths: Vec<String>,
) -> Result<Vec<NoteTitleEntry>, String> {
    let vault_path = state
        .config
        .lock()
        .map_err(|error| error.to_string())?
        .active_vault
        .clone()
        .ok_or_else(|| "No active vault".to_string())?;

    tauri::async_runtime::spawn_blocking(move || {
        operations::get_note_switcher_titles(&vault_path, &recent_paths)
    })
    .await
    .map_err(|error| error.to_string())?
}

// ── Graph ──

#[tauri::command]
pub async fn get_graph_data(
    state: State<'_, AppState>,
    vault_path: String,
) -> Result<crate::types::GraphData, String> {
    state.validate_vault(&vault_path)?;
    tauri::async_runtime::spawn_blocking(move || scan_graph_data(&vault_path))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn get_backlinks(
    state: State<'_, AppState>,
    vault_path: String,
    note_path: String,
) -> Result<crate::types::BacklinksData, String> {
    state.validate_vault(&vault_path)?;
    tauri::async_runtime::spawn_blocking(move || scan_backlinks(&vault_path, &note_path))
        .await
        .map_err(|error| error.to_string())?
}

/// One wiki-link occurrence in a note body. `target` is lowercased and has
/// `|alias`, `#heading` and `^block` removed; `display` is the rendered text.
struct WikiLinkOccurrence {
    target: String,
    display: String,
    start: usize,
    end: usize,
}

/// Note metadata and wiki-link occurrences collected by the shared vault scan.
struct ScannedNote {
    path: String,
    canonical_path: String,
    title: String,
    links: Vec<WikiLinkOccurrence>,
    body: Option<String>,
}

/// Wiki-link occurrences in `body`, in order, with `|alias`, `#heading` and `^block`
/// removed from the target and the display text preserved (inline scan, no regex).
fn extract_wiki_link_occurrences(body: &str) -> Vec<WikiLinkOccurrence> {
    let mut links = Vec::new();
    let bytes = body.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i + 1 < len {
        if bytes[i] == b'[' && bytes[i + 1] == b'[' {
            let link_start = i;
            i += 2;
            let content_start = i;
            while i + 1 < len && !(bytes[i] == b']' && bytes[i + 1] == b']') {
                i += 1;
            }
            if i + 1 < len {
                let link_raw = &body[content_start..i];
                if link_raw.starts_with("tag/") {
                    i += 2;
                    continue;
                }
                let (reference_raw, display_raw) = match link_raw.split_once('|') {
                    Some((reference, display)) => (reference, display),
                    None => (link_raw, link_raw),
                };
                // In a table cell the alias separator is written `\|`.
                let reference_raw = reference_raw.strip_suffix('\\').unwrap_or(reference_raw);
                let target = reference_raw
                    .split('#')
                    .next()
                    .unwrap_or(reference_raw)
                    .split('^')
                    .next()
                    .unwrap_or(reference_raw)
                    .trim()
                    .to_lowercase();
                let display = display_raw.trim();
                let display = if display.is_empty() {
                    reference_raw.trim()
                } else {
                    display
                };
                links.push(WikiLinkOccurrence {
                    target,
                    display: display.to_string(),
                    start: link_start,
                    end: i + 2,
                });
                i += 2;
            }
        } else {
            i += 1;
        }
    }
    links
}

#[cfg(test)]
mod graph_link_tests {
    use super::extract_wiki_link_occurrences;

    fn targets(body: &str) -> Vec<String> {
        extract_wiki_link_occurrences(body)
            .into_iter()
            .map(|occurrence| occurrence.target)
            .collect()
    }

    #[test]
    fn aliased_links_in_a_table_cell_are_found() {
        let body =
            "| a |\n| --- |\n| [[Home\\|start]] and [[Other]] and [[Deep/Note#part\\|x]] |\n";
        assert_eq!(targets(body), ["home", "other", "deep/note"]);
        assert_eq!(targets("[[Home|start]]"), ["home"]);
        assert_eq!(targets("[[tag/Home]] and [[Home]]"), ["home"]);
    }
}

fn scan_vault_notes(vault_path: &str, include_body: bool) -> Result<Vec<ScannedNote>, String> {
    use rayon::prelude::*;
    use std::collections::HashSet;

    let vault = std::path::Path::new(vault_path);
    let hn_dir = operations::helixnotes_dir(vault_path);

    // Collect every note path first. Cross-platform exclusion (string "/.helixnotes/" checks miss
    // Windows backslash paths; is_hidden also covers .stversions/.stfolder/.trash/.git).
    let candidates: Vec<PathBuf> = walkdir::WalkDir::new(vault)
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0 || (!operations::is_hidden(e.path()) && !e.path().starts_with(&hn_dir))
        })
        .filter_map(|e| e.ok())
        .filter(|entry| {
            let path = entry.path();
            path.is_file()
                && path.extension().and_then(|e| e.to_str()) == Some("md")
                // Skip Syncthing conflict files
                && !path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| name.contains(".sync-conflict-"))
        })
        .map(|entry| entry.into_path())
        .collect();

    // Deduplicate by canonical path (handles symlinks), keeping the first of each in walk order.
    let canonical: Vec<String> = candidates
        .par_iter()
        .map(|path| {
            path.canonicalize()
                .unwrap_or_else(|_| path.clone())
                .to_string_lossy()
                .to_string()
        })
        .collect();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let paths: Vec<(PathBuf, String)> = candidates
        .into_iter()
        .zip(canonical)
        .filter_map(|(path, canonical)| {
            seen_paths
                .insert(canonical.clone())
                .then_some((path, canonical))
        })
        .collect();

    let scanned: Vec<ScannedNote> = paths
        .par_iter()
        .map(|(path, canonical_path)| {
            let raw = std::fs::read_to_string(path).unwrap_or_default();
            // Fast title extraction: scan for "title: " line in frontmatter without full YAML parse
            let title = extract_title_fast(&raw).unwrap_or_else(|| {
                path.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string()
            });
            let links = extract_wiki_link_occurrences(&raw);
            ScannedNote {
                path: path.to_string_lossy().to_string(),
                canonical_path: canonical_path.clone(),
                title,
                links,
                body: include_body.then_some(raw),
            }
        })
        .collect();

    Ok(scanned)
}

fn resolve_link_targets(
    link: &str,
    title_to_idxs: &std::collections::HashMap<String, Vec<usize>>,
    relpath_to_idx: &std::collections::HashMap<String, usize>,
) -> Vec<usize> {
    if let Some(&target_idx) = relpath_to_idx.get(link) {
        return vec![target_idx];
    }
    if let Some(targets) = title_to_idxs.get(link) {
        return targets.clone();
    }
    if link.contains('/') {
        if let Some(seg) = link.rsplit('/').next() {
            if let Some(targets) = title_to_idxs.get(seg) {
                return targets.clone();
            }
        }
    }
    Vec::new()
}

fn scan_graph_data(vault_path: &str) -> Result<crate::types::GraphData, String> {
    use std::collections::HashMap;

    let vault = std::path::Path::new(vault_path);
    let notes = scan_vault_notes(vault_path, false)?;

    // Pass 1: collect ALL notes as nodes (no title deduplication - every note must appear)
    let mut graph_nodes = Vec::with_capacity(notes.len());
    // title → list of node indices (one title can map to multiple notes in different folders)
    let mut title_to_idxs: HashMap<String, Vec<usize>> = HashMap::new();
    // vault-relative path without extension → idx (for [[subfolder/note]] style links)
    let mut relpath_to_idx: HashMap<String, usize> = HashMap::new();

    for (idx, note) in notes.iter().enumerate() {
        title_to_idxs
            .entry(note.title.to_lowercase())
            .or_default()
            .push(idx);

        // Also index by vault-relative path without extension (e.g. "subfolder/note name")
        if let Ok(rel) = Path::new(&note.path).strip_prefix(vault) {
            let rel_no_ext = rel.with_extension("");
            // Normalize Windows backslashes so [[folder/note]] links resolve cross-platform.
            let rel_lower = rel_no_ext
                .to_string_lossy()
                .replace('\\', "/")
                .to_lowercase();
            relpath_to_idx.entry(rel_lower).or_insert(idx);
        }

        graph_nodes.push(crate::types::GraphNode {
            title: note.title.clone(),
            path: note.path.clone(),
        });
    }

    // Pass 2: resolve wiki-links to edges
    // edge_map: (src, tgt) → index in edges vec, used to detect reverse links
    let mut edges: Vec<crate::types::GraphEdge> = Vec::new();
    let mut edge_map: HashMap<(usize, usize), usize> = HashMap::new();

    let add_edge = |edges: &mut Vec<crate::types::GraphEdge>,
                    edge_map: &mut HashMap<(usize, usize), usize>,
                    src: usize,
                    tgt: usize| {
        if src == tgt {
            return;
        }
        if edge_map.contains_key(&(src, tgt)) {
            return;
        } // exact duplicate
        if let Some(&rev_idx) = edge_map.get(&(tgt, src)) {
            // Reverse direction already exists - mark it as bidirectional
            edges[rev_idx].bidirectional = true;
        } else {
            let idx = edges.len();
            edge_map.insert((src, tgt), idx);
            edges.push(crate::types::GraphEdge {
                source: src,
                target: tgt,
                bidirectional: false,
            });
        }
    };

    for (source_idx, note) in notes.iter().enumerate() {
        for link in &note.links {
            for target_idx in resolve_link_targets(&link.target, &title_to_idxs, &relpath_to_idx) {
                add_edge(&mut edges, &mut edge_map, source_idx, target_idx);
            }
        }
    }

    Ok(crate::types::GraphData {
        nodes: graph_nodes,
        edges,
    })
}

struct PendingMention {
    line: usize,
    before: String,
    link_text: String,
    after: String,
    occurrence: usize,
}

fn frontmatter_end(body: &str) -> usize {
    let trimmed = body.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    let offset = body.len() - trimmed.len();
    if !trimmed.starts_with("---") {
        return 0;
    }
    let after_open = &trimmed[3..];
    let Some(end) = after_open.find("\n---") else {
        return 0;
    };
    let mut end = offset + 3 + end + 4;
    while end < body.len() && body.as_bytes()[end] != b'\n' {
        end += 1;
    }
    if end < body.len() {
        end += 1;
    }
    end
}

fn fenced_code_ranges(body: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut open: Option<(u8, usize, usize)> = None;
    let mut offset = 0;
    for line in body.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let marker = trimmed.as_bytes().first().copied();
        if matches!(marker, Some(b'`') | Some(b'~')) {
            let marker = marker.unwrap();
            let run = trimmed.bytes().take_while(|byte| *byte == marker).count();
            if run >= 3 {
                match open {
                    None => open = Some((marker, run, offset)),
                    Some((open_marker, open_run, start))
                        if open_marker == marker && run >= open_run =>
                    {
                        ranges.push((start, offset + line.len()));
                        open = None;
                    }
                    Some(_) => {}
                }
            }
        }
        offset += line.len();
    }
    if let Some((_, _, start)) = open {
        ranges.push((start, body.len()));
    }
    ranges
}

fn inline_code_ranges(body: &str) -> Vec<(usize, usize)> {
    let bytes = body.as_bytes();
    let mut ranges = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'`' {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && bytes[index] == b'`' {
            index += 1;
        }
        let run = index - start;
        let mut scan = index;
        let mut closing_end = None;
        while scan < bytes.len() {
            if bytes[scan] == b'`' {
                let close_start = scan;
                while scan < bytes.len() && bytes[scan] == b'`' {
                    scan += 1;
                }
                if scan - close_start == run {
                    closing_end = Some(scan);
                    break;
                }
            } else {
                scan += 1;
            }
        }
        if let Some(end) = closing_end {
            ranges.push((start, end));
            index = end;
        }
    }
    ranges
}

fn clip_context(mut before: String, mut after: String, max_chars: usize) -> (String, String) {
    let before_chars = before.chars().count();
    let after_chars = after.chars().count();
    let total = before_chars + after_chars;
    if total <= max_chars {
        return (before, after);
    }
    let excess = total - max_chars;
    let mut trim_before = (excess / 2).min(before_chars.saturating_sub(60));
    let mut trim_after = (excess - trim_before).min(after_chars.saturating_sub(60));
    let remaining = excess - trim_before - trim_after;
    if remaining > 0 {
        let extra_before =
            remaining.min(before_chars.saturating_sub(60).saturating_sub(trim_before));
        trim_before += extra_before;
        trim_after += (remaining - extra_before)
            .min(after_chars.saturating_sub(60).saturating_sub(trim_after));
    }
    if trim_before > 0 {
        before = before.chars().skip(trim_before).collect();
    }
    if trim_after > 0 {
        after = after.chars().take(after_chars - trim_after).collect();
    }
    (before, after)
}

fn occurrence_is_in_body(body: &str, occurrence: &WikiLinkOccurrence) -> bool {
    occurrence.start <= occurrence.end
        && occurrence.end <= body.len()
        && body.is_char_boundary(occurrence.start)
        && body.is_char_boundary(occurrence.end)
}

fn build_backlink_mention_from_range(
    body: &str,
    start: usize,
    end: usize,
    link_text: &str,
    occurrence_index: usize,
) -> PendingMention {
    let line_start = body[..start].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let line_end = body[end..]
        .find('\n')
        .map(|i| end + i)
        .unwrap_or(body.len());
    let line = body[..start].bytes().filter(|byte| *byte == b'\n').count() + 1;

    let mut before = String::new();
    if line_start > 0 {
        let previous_end = line_start - 1;
        let previous_start = body[..previous_end].rfind('\n').map(|i| i + 1).unwrap_or(0);
        before.push_str(&body[previous_start..previous_end]);
        before.push('\n');
    }
    before.push_str(&body[line_start..start]);

    let mut after = String::new();
    after.push_str(&body[end..line_end]);
    if line_end < body.len() {
        let next_start = line_end + 1;
        let next_end = body[next_start..]
            .find('\n')
            .map(|i| next_start + i)
            .unwrap_or(body.len());
        after.push('\n');
        after.push_str(&body[next_start..next_end]);
    }

    let (before, after) = clip_context(before, after, 400);
    PendingMention {
        line,
        before,
        link_text: link_text.to_string(),
        after,
        occurrence: occurrence_index,
    }
}

fn build_backlink_mention(
    body: &str,
    occurrence: &WikiLinkOccurrence,
    occurrence_index: usize,
) -> PendingMention {
    build_backlink_mention_from_range(
        body,
        occurrence.start,
        occurrence.end,
        &occurrence.display,
        occurrence_index,
    )
}

fn finish_backlink_mentions(
    mut pending: Vec<PendingMention>,
    unlinked: bool,
) -> Vec<crate::types::BacklinkMention> {
    pending.sort_by_key(|mention| mention.line);
    pending.dedup_by_key(|mention| mention.line);
    pending
        .into_iter()
        .map(|pending| crate::types::BacklinkMention {
            line: pending.line,
            before: pending.before,
            link_text: pending.link_text,
            after: pending.after,
            occurrence: pending.occurrence,
            unlinked,
        })
        .collect()
}

fn is_ascii_word_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn respects_title_boundaries(body: &str, start: usize, end: usize, title: &str) -> bool {
    let requires_before = title.chars().next().is_some_and(is_ascii_word_char);
    if requires_before
        && body[..start]
            .chars()
            .next_back()
            .is_some_and(is_ascii_word_char)
    {
        return false;
    }
    let requires_after = title.chars().last().is_some_and(is_ascii_word_char);
    if requires_after && body[end..].chars().next().is_some_and(is_ascii_word_char) {
        return false;
    }
    true
}

/// Byte ranges of every complete `[[...]]` wiki-link in `body`, including tag references.
fn wiki_link_ranges(body: &str) -> Vec<(usize, usize)> {
    let bytes = body.as_bytes();
    let mut ranges = Vec::new();
    let mut index = 0;
    while index + 1 < bytes.len() {
        if bytes[index] == b'[' && bytes[index + 1] == b'[' {
            let start = index;
            let mut scan = index + 2;
            while scan + 1 < bytes.len() && !(bytes[scan] == b']' && bytes[scan + 1] == b']') {
                scan += 1;
            }
            if scan + 1 < bytes.len() {
                ranges.push((start, scan + 2));
                index = scan + 2;
                continue;
            }
            break;
        }
        index += 1;
    }
    ranges
}

fn scan_backlinks(
    vault_path: &str,
    note_path: &str,
) -> Result<crate::types::BacklinksData, String> {
    use std::collections::HashMap;

    let vault = Path::new(vault_path);
    let vault_canonical = vault
        .canonicalize()
        .map_err(|error| format!("Vault not found: {error}"))?;
    let requested = Path::new(note_path);
    let requested = if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        vault.join(requested)
    };
    let target_canonical = requested
        .canonicalize()
        .map_err(|error| format!("Note not found: {error}"))?;
    if !target_canonical.starts_with(&vault_canonical) {
        return Err("Note is outside the active vault".to_string());
    }
    let target_canonical = target_canonical.to_string_lossy().to_string();

    let notes = scan_vault_notes(vault_path, true)?;
    let mut title_to_idxs: HashMap<String, Vec<usize>> = HashMap::new();
    let mut relpath_to_idx: HashMap<String, usize> = HashMap::new();
    let mut target_idx = None;

    for (idx, note) in notes.iter().enumerate() {
        title_to_idxs
            .entry(note.title.to_lowercase())
            .or_default()
            .push(idx);
        if let Ok(rel) = Path::new(&note.path).strip_prefix(vault) {
            let rel_lower = rel
                .with_extension("")
                .to_string_lossy()
                .replace('\\', "/")
                .to_lowercase();
            relpath_to_idx.entry(rel_lower).or_insert(idx);
        }
        if note.canonical_path == target_canonical {
            target_idx = Some(idx);
        }
    }
    let target_idx =
        target_idx.ok_or_else(|| "Note is not part of the active vault".to_string())?;

    let target_title = notes[target_idx].title.trim().to_string();
    let title_pattern = if target_title.is_empty() {
        None
    } else {
        regex::RegexBuilder::new(&regex::escape(&target_title))
            .case_insensitive(true)
            .build()
            .ok()
    };

    let mut result = Vec::new();
    let mut unlinked_result = Vec::new();
    for (source_idx, note) in notes.iter().enumerate() {
        if source_idx == target_idx {
            continue;
        }
        let body = note.body.as_deref().unwrap_or_default();
        let has_raw_target_link = note.links.iter().any(|occurrence| {
            resolve_link_targets(&occurrence.target, &title_to_idxs, &relpath_to_idx)
                .contains(&target_idx)
        });
        let title_matches_present = title_pattern
            .as_ref()
            .is_some_and(|pattern| pattern.is_match(body));
        if !has_raw_target_link && !title_matches_present {
            continue;
        }
        let frontmatter_end = frontmatter_end(body);
        let fence_ranges = fenced_code_ranges(body);
        let inline_ranges = inline_code_ranges(body);

        let mut linked_pending = Vec::new();
        if has_raw_target_link {
            let excluded = |occurrence: &WikiLinkOccurrence| {
                !occurrence_is_in_body(body, occurrence)
                    || occurrence.start < frontmatter_end
                    || fence_ranges
                        .iter()
                        .any(|(start, end)| occurrence.start >= *start && occurrence.start < *end)
                    || inline_ranges
                        .iter()
                        .any(|(start, end)| occurrence.start >= *start && occurrence.start < *end)
            };

            let mut display_counts: HashMap<String, usize> = HashMap::new();
            let mut ranks: Vec<Option<usize>> = Vec::with_capacity(note.links.len());
            for occurrence in &note.links {
                if excluded(occurrence) {
                    ranks.push(None);
                    continue;
                }
                let next = display_counts
                    .entry(occurrence.display.clone())
                    .or_insert(0);
                ranks.push(Some(*next));
                *next += 1;
            }

            for (occurrence, rank) in note.links.iter().zip(ranks.iter()) {
                let Some(rank) = *rank else { continue };
                if !resolve_link_targets(&occurrence.target, &title_to_idxs, &relpath_to_idx)
                    .contains(&target_idx)
                {
                    continue;
                }
                linked_pending.push(build_backlink_mention(body, occurrence, rank));
            }
        }

        let linked_mentions = finish_backlink_mentions(linked_pending, false);
        if !linked_mentions.is_empty() {
            result.push(crate::types::BacklinkNote {
                source_path: note.path.clone(),
                source_title: note.title.clone(),
                mentions: linked_mentions,
            });
            continue;
        }

        if !title_matches_present {
            continue;
        }
        let Some(pattern) = &title_pattern else {
            continue;
        };
        let wiki_ranges = wiki_link_ranges(body);
        let overlaps = |start: usize, end: usize, ranges: &[(usize, usize)]| {
            ranges
                .iter()
                .any(|(range_start, range_end)| start < *range_end && end > *range_start)
        };
        let mut text_counts: HashMap<String, usize> = HashMap::new();
        let mut pending = Vec::new();
        for matched in pattern.find_iter(body) {
            let start = matched.start();
            let end = matched.end();
            if start < frontmatter_end
                || overlaps(start, end, &fence_ranges)
                || overlaps(start, end, &inline_ranges)
                || overlaps(start, end, &wiki_ranges)
                || !respects_title_boundaries(body, start, end, &target_title)
            {
                continue;
            }
            let matched_text = matched.as_str();
            let occurrence = {
                let next = text_counts.entry(matched_text.to_string()).or_insert(0);
                let occurrence = *next;
                *next += 1;
                occurrence
            };
            pending.push(build_backlink_mention_from_range(
                body,
                start,
                end,
                matched_text,
                occurrence,
            ));
        }
        let mentions = finish_backlink_mentions(pending, true);
        if mentions.is_empty() {
            continue;
        }
        unlinked_result.push(crate::types::BacklinkNote {
            source_path: note.path.clone(),
            source_title: note.title.clone(),
            mentions,
        });
    }

    let sort_notes = |notes: &mut Vec<crate::types::BacklinkNote>| {
        notes.sort_by(|left, right| {
            left.source_title
                .to_lowercase()
                .cmp(&right.source_title.to_lowercase())
                .then_with(|| left.source_path.cmp(&right.source_path))
        });
    };
    sort_notes(&mut result);
    sort_notes(&mut unlinked_result);

    Ok(crate::types::BacklinksData {
        notes: result,
        unlinked_notes: unlinked_result,
    })
}

/// Fast title extraction from frontmatter without full YAML parsing.
/// Scans for `title: ...` line within `---` fences.
fn extract_title_fast(raw: &str) -> Option<String> {
    let trimmed = raw.trim_start();
    if !trimmed.starts_with("---") {
        return None;
    }
    // Find the closing ---
    let after_open = &trimmed[3..];
    let end = after_open.find("\n---")?;
    let frontmatter = &after_open[..end];
    for line in frontmatter.lines() {
        let line = line.trim();
        if let Some(title) = line.strip_prefix("title:") {
            let val = title.trim();
            // Strip surrounding quotes
            if (val.starts_with('"') && val.ends_with('"'))
                || (val.starts_with('\'') && val.ends_with('\''))
            {
                return Some(val[1..val.len() - 1].to_string());
            }
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

// ── Tasks ──

#[tauri::command]
pub async fn get_tasks(
    state: State<'_, AppState>,
    note_path: Option<String>,
) -> Result<Vec<TaskItem>, String> {
    let vault_path = state
        .config
        .lock()
        .map_err(|error| error.to_string())?
        .active_vault
        .clone()
        .ok_or("No active vault")?;
    tauri::async_runtime::spawn_blocking(move || scan_tasks(&vault_path, note_path.as_deref()))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn get_due_task_notifications(
    state: State<'_, AppState>,
) -> Result<Vec<TaskItem>, String> {
    let vault_path = state
        .config
        .lock()
        .map_err(|error| error.to_string())?
        .active_vault
        .clone()
        .ok_or("No active vault")?;
    tauri::async_runtime::spawn_blocking(move || scan_due_task_notifications(&vault_path))
        .await
        .map_err(|error| error.to_string())?
}

fn collect_task_note_paths(vault_path: &str) -> Vec<PathBuf> {
    let vault = Path::new(vault_path);
    let hn_dir = operations::helixnotes_dir(vault_path);
    walkdir::WalkDir::new(vault)
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() == 0
                || (!operations::is_hidden(entry.path()) && !entry.path().starts_with(&hn_dir))
        })
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry.file_type().is_file()
                && entry
                    .path()
                    .extension()
                    .and_then(|extension| extension.to_str())
                    == Some("md")
        })
        .map(|entry| entry.into_path())
        .collect()
}

fn scan_tasks(vault_path: &str, note_path: Option<&str>) -> Result<Vec<TaskItem>, String> {
    use rayon::prelude::*;

    if let Some(path) = note_path {
        let note = operations::read_vault_note(vault_path, path)?;
        return Ok(parse_note_tasks(path, &note.meta.title, &note.content));
    }

    let paths = collect_task_note_paths(vault_path);
    Ok(paths
        .par_iter()
        .flat_map(|path| {
            let Ok(raw) = std::fs::read_to_string(path) else {
                return Vec::new();
            };
            let filename = path.file_name().unwrap_or_default().to_string_lossy();
            let (meta, body) = crate::vault::frontmatter::parse_note(&raw, &filename);
            parse_note_tasks(&path.to_string_lossy(), &meta.title, &body)
        })
        .collect())
}

/// Notification checks only need open tasks with a time-of-day due; skip
/// files without any due token before parsing their task lines.
fn scan_due_task_notifications(vault_path: &str) -> Result<Vec<TaskItem>, String> {
    use rayon::prelude::*;

    let paths = collect_task_note_paths(vault_path);
    Ok(paths
        .par_iter()
        .flat_map(|path| {
            let Ok(raw) = std::fs::read_to_string(path) else {
                return Vec::new();
            };
            if !raw
                .as_bytes()
                .windows(4)
                .any(|window| window.eq_ignore_ascii_case(b"due:"))
            {
                return Vec::new();
            }
            let filename = path.file_name().unwrap_or_default().to_string_lossy();
            let (meta, body) = crate::vault::frontmatter::parse_note(&raw, &filename);
            parse_note_tasks(&path.to_string_lossy(), &meta.title, &body)
                .into_iter()
                .filter(|task| {
                    !task.completed
                        && task
                            .due
                            .as_deref()
                            .is_some_and(|due| due.contains('T') || due.contains('t'))
                })
                .collect()
        })
        .collect())
}

use std::sync::LazyLock;

static TASK_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"^\s*(?:>\s*)*(?:[-*+]|\d+[.)])\s+\[([ xX])\]\s+(.+?)\s*$").unwrap()
});
static DUE_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r"(?i)\bdue:(\d{4}-\d{2}-\d{2}(?:[Tt]\d{2}:\d{2}(?::\d{2})?(?:[Zz]|[+-]\d{2}:?\d{2})?)?)\b",
    )
    .unwrap()
});
static PRIORITY_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)(?:^|\s)!(high|medium|med|low)\b").unwrap());
static RECUR_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)\brecur:(daily|weekly|monthly|yearly)\b").unwrap());
/// Any `recur:` token, valid value or not; keeps invalid tokens out of task display text.
static RECUR_TOKEN_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)\brecur:\w+\b").unwrap());
static UNTIL_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)\buntil:(\d{4}-\d{2}-\d{2})\b").unwrap());
/// `due:` token plus its separating space, for rewriting a task line in place.
static SET_DUE_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r"(?i)(?:^|\s)due:\d{4}-\d{2}-\d{2}(?:[Tt]\d{2}:\d{2}(?::\d{2})?(?:[Zz]|[+-]\d{2}:?\d{2})?)?\b",
    )
    .unwrap()
});
static SET_PRIORITY_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)(?:^|\s)!(?:high|medium|med|low)\b").unwrap());
/// `recur:` token plus its separating space, for rewriting a task line in place.
static SET_RECUR_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)(?:^|\s)recur:\w+").unwrap());
static SET_UNTIL_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)(?:^|\s)until:\d{4}-\d{2}-\d{2}\b").unwrap());

fn is_valid_date(value: &str) -> bool {
    value.len() == 10
        && value.is_ascii()
        && chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok()
}

fn is_valid_due_value(value: &str) -> bool {
    if value.len() < 10 || !value.is_ascii() {
        return false;
    }
    if chrono::NaiveDate::parse_from_str(&value[..10], "%Y-%m-%d").is_err() {
        return false;
    }
    if value.len() == 10 {
        return true;
    }
    if !matches!(value.as_bytes()[10], b'T' | b't') {
        return false;
    }
    let rest = &value[11..];
    let zone_pos = rest.find(['Z', 'z', '+', '-']);
    let (time_part, zone) = match zone_pos {
        Some(index) => (&rest[..index], Some(&rest[index..])),
        None => (rest, None),
    };
    let format = match time_part.len() {
        5 => "%H:%M",
        8 => "%H:%M:%S",
        _ => return false,
    };
    if chrono::NaiveTime::parse_from_str(time_part, format).is_err() {
        return false;
    }
    match zone {
        None => true,
        Some(zone) if zone.eq_ignore_ascii_case("Z") => true,
        Some(zone) => {
            let bytes = zone.as_bytes();
            if bytes.len() < 5 || !matches!(bytes[0], b'+' | b'-') {
                return false;
            }
            let digits = &zone[1..];
            let (hours, minutes) = if digits.len() == 4 {
                (&digits[0..2], &digits[2..4])
            } else if digits.len() == 5 && digits.as_bytes()[2] == b':' {
                (&digits[0..2], &digits[3..5])
            } else {
                return false;
            };
            let (Ok(hours), Ok(minutes)) = (hours.parse::<u32>(), minutes.parse::<u32>()) else {
                return false;
            };
            hours < 24 && minutes < 60
        }
    }
}

/// Mask inline code spans and URLs so metadata regexes ignore tokens inside them.
fn task_mask(line: &str) -> String {
    let mut bytes = line.as_bytes().to_vec();
    let mut ranges = inline_code_ranges(line);
    let bytes_ref = line.as_bytes();
    let mut index = 0;
    while index + 4 <= bytes_ref.len() {
        let rest = &line[index..];
        let is_url = rest.starts_with("http://")
            || rest.starts_with("https://")
            || rest.starts_with("HTTP://")
            || rest.starts_with("HTTPS://")
            || rest.starts_with("www.");
        if !is_url {
            index += rest.chars().next().map(char::len_utf8).unwrap_or(1);
            continue;
        }
        let start = index;
        while index < bytes_ref.len()
            && !bytes_ref[index].is_ascii_whitespace()
            && !matches!(bytes_ref[index], b')' | b']' | b'>' | b'"' | b'\'')
        {
            index += 1;
        }
        ranges.push((start, index));
    }
    for (start, end) in ranges {
        let start = start.min(bytes.len());
        let end = end.min(bytes.len());
        for byte in &mut bytes[start..end] {
            *byte = b' ';
        }
    }
    String::from_utf8(bytes).unwrap_or_default()
}

fn remove_ranges(text: &str, ranges: &[(usize, usize)]) -> String {
    if ranges.is_empty() {
        return text.to_string();
    }
    let mut skip = vec![false; text.len()];
    for &(start, end) in ranges {
        let start = start.min(text.len());
        let end = end.min(text.len());
        for byte in &mut skip[start..end] {
            *byte = true;
        }
    }
    let mut output = String::with_capacity(text.len());
    for (index, ch) in text.char_indices() {
        if !skip[index] {
            output.push(ch);
        }
    }
    output
}

fn strip_task_tokens(line: &str, patterns: &[&regex::Regex]) -> String {
    let masked = task_mask(line);
    let mut ranges = Vec::new();
    for pattern in patterns {
        for found in pattern.find_iter(&masked) {
            ranges.push((found.start(), found.end()));
        }
    }
    remove_ranges(line, &ranges).trim_end().to_string()
}

fn parse_task_line(
    note_path: &str,
    note_title: &str,
    line_number: usize,
    line: &str,
) -> Option<TaskItem> {
    let caps = TASK_RE.captures(line)?;
    let completed = !caps[1].trim().is_empty();
    let content = &caps[2];
    let masked = task_mask(content);
    let due = DUE_RE.captures(&masked).and_then(|captures| {
        let value = captures[1].to_string();
        is_valid_due_value(&value).then_some(value)
    });
    let priority = PRIORITY_RE.captures(&masked).map(|captures| {
        let priority = captures[1].to_lowercase();
        if priority == "medium" {
            "med".to_string()
        } else {
            priority
        }
    });
    let recur = RECUR_RE
        .captures(&masked)
        .map(|captures| captures[1].to_lowercase());
    let until = UNTIL_RE.captures(&masked).and_then(|captures| {
        let value = captures[1].to_string();
        is_valid_date(&value).then_some(value)
    });

    let mut ranges = Vec::new();
    for captures in DUE_RE.captures_iter(&masked) {
        if is_valid_due_value(&captures[1]) {
            if let Some(full) = captures.get(0) {
                ranges.push((full.start(), full.end()));
            }
        }
    }
    for found in RECUR_TOKEN_RE.find_iter(&masked) {
        ranges.push((found.start(), found.end()));
    }
    for captures in UNTIL_RE.captures_iter(&masked) {
        if is_valid_date(&captures[1]) {
            if let Some(full) = captures.get(0) {
                ranges.push((full.start(), full.end()));
            }
        }
    }
    for found in PRIORITY_RE.find_iter(&masked) {
        ranges.push((found.start(), found.end()));
    }
    let text = remove_ranges(content, &ranges);
    Some(TaskItem {
        note_path: note_path.to_string(),
        note_title: note_title.to_string(),
        line: line_number,
        raw_line: line.to_string(),
        text: text.split_whitespace().collect::<Vec<_>>().join(" "),
        completed,
        due,
        recur,
        until,
        priority,
    })
}

fn parse_note_tasks(note_path: &str, note_title: &str, body: &str) -> Vec<TaskItem> {
    body.lines()
        .enumerate()
        .filter_map(|(line_number, line)| parse_task_line(note_path, note_title, line_number, line))
        .collect()
}

#[cfg(test)]
mod note_title_scan_tests {
    use super::scan_all_note_titles;
    use std::fs;

    #[test]
    fn titles_come_from_complete_frontmatter_with_filename_fallback_and_relative_paths() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        fs::create_dir(&vault).unwrap();
        let tags = (0..200)
            .map(|index| format!("tag-{index}"))
            .collect::<Vec<_>>()
            .join(", ");
        fs::create_dir_all(vault.join("Notebook/.helixnotes")).unwrap();
        fs::create_dir_all(vault.join(".helixnotes/history")).unwrap();
        fs::write(
            vault.join("Notebook/Long.md"),
            format!("---\ntags: [{tags}]\ntitle: Long Title\n---\n# Long Title\n"),
        )
        .unwrap();
        fs::write(vault.join("Plain.md"), "# No frontmatter\n").unwrap();
        fs::write(
            vault.join(".helixnotes/history/Old.md"),
            "---\ntitle: Old\n---\n",
        )
        .unwrap();
        fs::write(vault.join("Other.txt"), "---\ntitle: Skip\n---\n").unwrap();

        let mut titles = scan_all_note_titles(vault.to_str().unwrap()).unwrap();
        titles.sort_by(|a, b| a.path.cmp(&b.path));
        let found: Vec<_> = titles
            .iter()
            .map(|t| (t.path.as_str(), t.title.as_str()))
            .collect();
        assert_eq!(
            found,
            [("Notebook/Long.md", "Long Title"), ("Plain.md", "Plain")]
        );
    }
}

#[cfg(test)]
mod graph_scan_tests {
    use super::scan_graph_data;
    use std::fs;

    #[test]
    fn graph_links_resolve_by_path_and_title_and_mark_reverse_links() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        fs::create_dir_all(vault.join("folder")).unwrap();
        fs::create_dir_all(vault.join("other")).unwrap();
        fs::create_dir_all(vault.join(".helixnotes")).unwrap();
        let write = |path: &str, text: &str| fs::write(vault.join(path), text).unwrap();
        write("A.md", "---\ntitle: \"Alpha\"\n---\n[[Beta]] [[folder/C|alias]] [[Twin#Head]] [[missing]] [[unterminated");
        write(
            "B.md",
            "---\ntitle: Beta\n---\nback to [[alpha]] and [[Beta]] and [[nested/ghost/Beta]]",
        );
        write("folder/C.md", "---\ntitle: Gamma\n---\n[[A^block]]");
        write("folder/Twin.md", "---\ntitle: Twin\n---\n");
        write("other/Twin.md", "---\ntitle: Twin\n---\n");
        write("A.sync-conflict-20260101.md", "[[Beta]]");
        write(".helixnotes/Hidden.md", "[[Beta]]");
        write("ignored.txt", "[[Beta]]");

        let graph = scan_graph_data(vault.to_str().unwrap()).unwrap();
        let name = |index: usize| {
            let node = &graph.nodes[index];
            let relative = node.path.strip_prefix(vault.to_str().unwrap()).unwrap();
            format!(
                "{}|{}",
                relative.trim_start_matches(['/', '\\']).replace('\\', "/"),
                node.title
            )
        };
        let mut nodes: Vec<_> = (0..graph.nodes.len()).map(name).collect();
        nodes.sort();
        assert_eq!(
            nodes,
            [
                "A.md|Alpha",
                "B.md|Beta",
                "folder/C.md|Gamma",
                "folder/Twin.md|Twin",
                "other/Twin.md|Twin"
            ]
        );
        let mut edges: Vec<_> = graph
            .edges
            .iter()
            .map(|edge| {
                let mut pair = [name(edge.source), name(edge.target)];
                // Which side of a two-way link is stored first follows directory order.
                if edge.bidirectional {
                    pair.sort();
                }
                format!("{}>{}:{}", pair[0], pair[1], edge.bidirectional)
            })
            .collect();
        edges.sort();
        assert_eq!(
            edges,
            [
                "A.md|Alpha>B.md|Beta:true",
                "A.md|Alpha>folder/C.md|Gamma:true",
                "A.md|Alpha>folder/Twin.md|Twin:false",
                "A.md|Alpha>other/Twin.md|Twin:false",
            ]
        );
    }
}

#[cfg(test)]
mod backlink_scan_tests {
    use super::{occurrence_is_in_body, scan_backlinks, WikiLinkOccurrence};
    use std::fs;

    fn write(path: &std::path::Path, text: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
    }

    #[test]
    fn backlinks_resolve_alias_heading_path_table_and_occurrence() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        write(&vault.join("Target.md"), "---\ntitle: Target\n---\n");
        write(
            &vault.join("folder/Target.md"),
            "---\ntitle: Folder Target\n---\n",
        );
        write(
            &vault.join("Source.md"),
            "---\ntitle: Source\n---\nBefore line\nSee [[Target|alias]] and [[folder/Target#Heading|folder alias]] here.\n| [[Target\\|cell]] |\nAfter line\n",
        );
        write(
            &vault.join("Dup.md"),
            "---\ntitle: Dup\n---\n[[Target|same]]\nmiddle\n[[Target|same]]\n",
        );

        let data = scan_backlinks(
            vault.to_str().unwrap(),
            vault.join("Target.md").to_str().unwrap(),
        )
        .unwrap();
        let source = data
            .notes
            .iter()
            .find(|n| n.source_title == "Source")
            .unwrap();
        assert_eq!(source.mentions.len(), 2);
        assert_eq!(source.mentions[0].line, 5);
        assert_eq!(source.mentions[0].link_text, "alias");
        assert_eq!(source.mentions[0].occurrence, 0);
        assert!(source.mentions[0].before.contains("Before line"));
        assert!(source.mentions[0].after.contains("here."));
        assert!(!source.mentions[0].before.ends_with("[["));
        assert!(!source.mentions[0].after.starts_with("]]"));
        assert_eq!(source.mentions[1].line, 6);
        assert_eq!(source.mentions[1].link_text, "cell");

        let dup = data.notes.iter().find(|n| n.source_title == "Dup").unwrap();
        assert_eq!(
            dup.mentions
                .iter()
                .map(|m| m.occurrence)
                .collect::<Vec<_>>(),
            [0, 1]
        );
    }

    #[test]
    fn backlinks_skip_frontmatter_fenced_and_inline_code() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        write(&vault.join("Target.md"), "---\ntitle: Target\n---\n");
        write(
            &vault.join("Source.md"),
            "---\ntitle: Source\nrelated: \"[[Target]]\"\n---\n```\n[[Target]]\n```\nInline `[[Target]]` here.\nVisible [[Target]] here.\n",
        );

        let data = scan_backlinks(
            vault.to_str().unwrap(),
            vault.join("Target.md").to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(data.notes.len(), 1);
        assert_eq!(data.notes[0].mentions.len(), 1);
        assert_eq!(data.notes[0].mentions[0].line, 9);
    }

    #[test]
    fn backlinks_collapse_duplicate_links_and_clip_context() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        write(&vault.join("Target.md"), "---\ntitle: Target\n---\n");
        let long_before = "x".repeat(500);
        let long_after = "y".repeat(500);
        write(
            &vault.join("Source.md"),
            &format!("---\ntitle: Source\n---\n{long_before} [[Target]] [[Target]] {long_after}\n"),
        );

        let data = scan_backlinks(
            vault.to_str().unwrap(),
            vault.join("Target.md").to_str().unwrap(),
        )
        .unwrap();
        let mention = &data.notes[0].mentions[0];
        assert_eq!(data.notes[0].mentions.len(), 1);
        assert!(mention.before.len() + mention.after.len() <= 400);
        assert_eq!(mention.link_text, "Target");
    }

    #[test]
    fn backlinks_occurrence_counts_all_same_display_wiki_links() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        write(&vault.join("Target.md"), "---\ntitle: Target\n---\n");
        write(&vault.join("Other.md"), "---\ntitle: Other\n---\n");
        write(
            &vault.join("Source.md"),
            "---\ntitle: Source\n---\n[[Target|same]] [[Target|same]]\n[[Other|same]]\n[[Target|same]]\n",
        );

        let data = scan_backlinks(
            vault.to_str().unwrap(),
            vault.join("Target.md").to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(data.notes.len(), 1);
        let mentions = &data.notes[0].mentions;
        assert_eq!(mentions.len(), 2);
        assert_eq!(mentions[0].line, 4);
        assert_eq!(mentions[0].occurrence, 0);
        assert_eq!(mentions[1].line, 6);
        assert_eq!(mentions[1].occurrence, 3);
    }

    #[test]
    fn backlinks_skip_double_backtick_spans_and_nested_fences() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        write(&vault.join("Target.md"), "---\ntitle: Target\n---\n");
        write(
            &vault.join("Source.md"),
            "---\ntitle: Source\n---\nDouble ``[[Target]]`` span.\nUnmatched ` tick then [[Target]] visible.\n````\n```\n[[Target]]\n````\nVisible [[Target]] again.\n",
        );

        let data = scan_backlinks(
            vault.to_str().unwrap(),
            vault.join("Target.md").to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(data.notes.len(), 1);
        let lines: Vec<usize> = data.notes[0]
            .mentions
            .iter()
            .map(|mention| mention.line)
            .collect();
        assert_eq!(lines, [5, 10]);
    }

    #[test]
    fn unlinked_mentions_match_case_insensitively_and_keep_body_casing() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        write(
            &vault.join("Target.md"),
            "---\ntitle: Target\n---\nTarget mentions itself.\n",
        );
        write(
            &vault.join("Source.md"),
            "---\ntitle: Source\n---\nSee target and TARGET on one line.\nThen TARGET again.\n",
        );

        let data = scan_backlinks(
            vault.to_str().unwrap(),
            vault.join("Target.md").to_str().unwrap(),
        )
        .unwrap();
        assert!(data.notes.is_empty());
        assert_eq!(data.unlinked_notes.len(), 1);
        let source = &data.unlinked_notes[0];
        assert_eq!(source.source_title, "Source");
        assert_eq!(source.mentions.len(), 2);
        assert_eq!(source.mentions[0].line, 4);
        assert_eq!(source.mentions[0].link_text, "target");
        assert_eq!(source.mentions[0].occurrence, 0);
        assert!(source.mentions[0].unlinked);
        assert_eq!(source.mentions[1].line, 5);
        assert_eq!(source.mentions[1].link_text, "TARGET");
        assert_eq!(source.mentions[1].occurrence, 1);
        assert!(source.mentions[1].unlinked);
    }

    #[test]
    fn unlinked_mentions_handle_japanese_titles_and_unicode_offsets() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        write(&vault.join("Target.md"), "---\ntitle: 設計メモ\n---\n");
        write(
            &vault.join("Source.md"),
            "---\ntitle: 振り返り\n---\n昨日の設計メモを確認した。\n",
        );

        let data = scan_backlinks(
            vault.to_str().unwrap(),
            vault.join("Target.md").to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(data.unlinked_notes.len(), 1);
        let mention = &data.unlinked_notes[0].mentions[0];
        assert_eq!(mention.line, 4);
        assert_eq!(mention.link_text, "設計メモ");
        assert!(mention.before.contains("昨日の"));
        assert!(mention.after.contains("を確認した。"));
        assert!(mention.unlinked);
    }

    #[test]
    fn unlinked_mentions_skip_frontmatter_code_and_wiki_links() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        write(&vault.join("Target.md"), "---\ntitle: Target\n---\n");
        write(
            &vault.join("Source.md"),
            "---\ntitle: Source\nrelated: Target\n---\n```\nTarget in fence\n```\nInline `Target` code.\n[[Other|Target]] and [[Target Note]] stay excluded.\nVisible TARGET mention.\n",
        );

        let data = scan_backlinks(
            vault.to_str().unwrap(),
            vault.join("Target.md").to_str().unwrap(),
        )
        .unwrap();
        let source = data
            .unlinked_notes
            .iter()
            .find(|note| note.source_title == "Source")
            .unwrap();
        assert_eq!(source.mentions.len(), 1);
        assert_eq!(source.mentions[0].line, 10);
        assert_eq!(source.mentions[0].link_text, "TARGET");
        assert!(source.mentions[0].unlinked);
    }

    #[test]
    fn unlinked_mentions_keep_linked_notes_separate_and_skip_self() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        write(
            &vault.join("Target.md"),
            "---\ntitle: Target\n---\nBody mentions Target but self is skipped.\n",
        );
        write(
            &vault.join("Linked.md"),
            "---\ntitle: Linked\n---\nThis note says Target plainly and links [[Target]].\n",
        );
        write(
            &vault.join("Plain.md"),
            "---\ntitle: Plain\n---\nThis note only says Target.\n",
        );

        let data = scan_backlinks(
            vault.to_str().unwrap(),
            vault.join("Target.md").to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(data.notes.len(), 1);
        assert_eq!(data.notes[0].source_title, "Linked");
        assert_eq!(data.notes[0].mentions.len(), 1);
        assert!(!data.notes[0].mentions[0].unlinked);

        assert_eq!(data.unlinked_notes.len(), 1);
        assert_eq!(data.unlinked_notes[0].source_title, "Plain");
        assert_eq!(data.unlinked_notes[0].mentions.len(), 1);
        assert!(data.unlinked_notes[0].mentions[0].unlinked);
    }

    #[test]
    fn excluded_links_do_not_make_a_note_linked() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        write(&vault.join("Target.md"), "---\ntitle: Target\n---\n");
        write(
            &vault.join("Inline.md"),
            "---\ntitle: Inline\n---\n`[[Target]]` and Target plain.\n",
        );
        write(
            &vault.join("Front.md"),
            "---\ntitle: Front\nrelated: \"[[Target]]\"\n---\nPlain Target after frontmatter.\n",
        );
        write(
            &vault.join("Fence.md"),
            "---\ntitle: Fence\n---\n```\n[[Target]]\n```\nPlain Target after fence.\n",
        );

        let data = scan_backlinks(
            vault.to_str().unwrap(),
            vault.join("Target.md").to_str().unwrap(),
        )
        .unwrap();
        assert!(data.notes.is_empty());
        assert_eq!(data.unlinked_notes.len(), 3);
        for title in ["Inline", "Front", "Fence"] {
            let note = data
                .unlinked_notes
                .iter()
                .find(|note| note.source_title == title)
                .unwrap();
            assert_eq!(note.mentions.len(), 1, "{title}");
            assert_eq!(note.mentions[0].link_text, "Target", "{title}");
            assert!(note.mentions[0].unlinked, "{title}");
        }
        let inline = data
            .unlinked_notes
            .iter()
            .find(|note| note.source_title == "Inline")
            .unwrap();
        assert_eq!(inline.mentions[0].line, 4);
        let front = data
            .unlinked_notes
            .iter()
            .find(|note| note.source_title == "Front")
            .unwrap();
        assert_eq!(front.mentions[0].line, 5);
        let fence = data
            .unlinked_notes
            .iter()
            .find(|note| note.source_title == "Fence")
            .unwrap();
        assert_eq!(fence.mentions[0].line, 7);
    }

    #[test]
    fn unlinked_titles_with_regex_special_characters_are_matched_literally() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        let titles = [
            ("One.md", "C++ (notes)"),
            ("Two.md", "a.b"),
            ("Three.md", "[x]"),
        ];
        for (file, title) in titles {
            write(&vault.join(file), &format!("---\ntitle: {title}\n---\n"));
        }
        write(
            &vault.join("Source.md"),
            "---\ntitle: Source\n---\nUse C++ (notes), a.b, and [x] here.\n",
        );

        for (file, title) in titles {
            let data = scan_backlinks(vault.to_str().unwrap(), vault.join(file).to_str().unwrap())
                .unwrap();
            let source = data
                .unlinked_notes
                .iter()
                .find(|note| note.source_title == "Source")
                .unwrap();
            assert_eq!(source.mentions.len(), 1, "{title}");
            assert_eq!(source.mentions[0].link_text, title);
        }
    }

    #[test]
    fn unlinked_empty_or_whitespace_titles_are_skipped() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        write(&vault.join("Empty.md"), "---\ntitle: \"\"\n---\n");
        write(&vault.join("Blank.md"), "---\ntitle: \"   \"\n---\n");
        write(
            &vault.join("Source.md"),
            "---\ntitle: Source\n---\nPlain Source body.\n",
        );

        for file in ["Empty.md", "Blank.md"] {
            let data = scan_backlinks(vault.to_str().unwrap(), vault.join(file).to_str().unwrap())
                .unwrap();
            assert!(data.unlinked_notes.is_empty(), "{file}");
        }
    }

    #[test]
    fn unlinked_mentions_require_ascii_word_boundaries_but_allow_japanese_adjacency() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        write(&vault.join("Note.md"), "---\ntitle: Note\n---\n");
        write(&vault.join("Kernel.md"), "---\ntitle: Linux Kernel\n---\n");
        write(
            &vault.join("Source.md"),
            "---\ntitle: Source\n---\nnotebook\nNote here\nnote_2\nLinux Kernelを使う。\n",
        );

        let note_data = scan_backlinks(
            vault.to_str().unwrap(),
            vault.join("Note.md").to_str().unwrap(),
        )
        .unwrap();
        let note_source = note_data
            .unlinked_notes
            .iter()
            .find(|note| note.source_title == "Source")
            .unwrap();
        assert_eq!(note_source.mentions.len(), 1);
        assert_eq!(note_source.mentions[0].line, 5);
        assert_eq!(note_source.mentions[0].link_text, "Note");

        let kernel_data = scan_backlinks(
            vault.to_str().unwrap(),
            vault.join("Kernel.md").to_str().unwrap(),
        )
        .unwrap();
        let kernel_source = kernel_data
            .unlinked_notes
            .iter()
            .find(|note| note.source_title == "Source")
            .unwrap();
        assert_eq!(kernel_source.mentions.len(), 1);
        assert_eq!(kernel_source.mentions[0].link_text, "Linux Kernel");
        assert!(kernel_source.mentions[0].after.contains("を使う。"));
    }

    #[test]
    fn stale_occurrence_offsets_are_rejected() {
        let body = "abc";
        let occurrence = |start, end| WikiLinkOccurrence {
            target: "x".to_string(),
            display: "x".to_string(),
            start,
            end,
        };
        assert!(occurrence_is_in_body(body, &occurrence(0, 3)));
        assert!(!occurrence_is_in_body(body, &occurrence(4, 5)));
        assert!(!occurrence_is_in_body(body, &occurrence(3, 1)));
    }

    #[test]
    fn backlinks_reject_note_outside_vault() {
        let parent = tempfile::tempdir().unwrap();
        let vault = parent.path().join("vault");
        let outside = parent.path().join("outside.md");
        write(&vault.join("Target.md"), "---\ntitle: Target\n---\n");
        write(&outside, "---\ntitle: Outside\n---\n");

        assert!(scan_backlinks(vault.to_str().unwrap(), outside.to_str().unwrap()).is_err());
    }
}

#[cfg(test)]
mod dot_named_vault_tests {
    use super::{scan_all_note_titles, scan_graph_data, scan_tasks};
    use std::fs;

    #[test]
    fn vault_scans_do_not_treat_a_dot_named_vault_folder_as_hidden() {
        // tempdir() names its folder ".tmpXXXX", like a vault kept in ~/.notes.
        let vault = tempfile::tempdir().unwrap();
        assert!(vault
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with('.'));
        let vault_path = vault.path().to_str().unwrap();
        fs::write(
            vault.path().join("A.md"),
            "---\ntitle: Alpha\n---\n[[Beta]]\n- [ ] Task\n",
        )
        .unwrap();
        fs::write(
            vault.path().join("B.md"),
            "---\ntitle: Beta\n---\n[[Alpha]]\n",
        )
        .unwrap();

        assert_eq!(scan_all_note_titles(vault_path).unwrap().len(), 2);
        let graph = scan_graph_data(vault_path).unwrap();
        assert_eq!((graph.nodes.len(), graph.edges.len()), (2, 1));
        assert_eq!(scan_tasks(vault_path, None).unwrap().len(), 1);
    }
}

#[cfg(test)]
mod task_tests {
    use super::{
        is_valid_due_value, next_recurring_line, parse_note_tasks, reconcile_recurring_tasks,
        remove_spawned_recurring_line, scan_due_task_notifications, scan_tasks, set_due_on_line,
        set_recur_on_line, set_until_on_line,
    };
    use chrono::{NaiveDate, NaiveTime};

    fn midnight() -> NaiveTime {
        NaiveTime::from_hms_opt(0, 0, 0).unwrap()
    }

    #[test]
    fn targeted_task_scan_limits_results_and_keeps_task_metadata() {
        let vault = tempfile::tempdir().unwrap();
        let selected = vault.path().join("Selected.md");
        std::fs::write(
            &selected,
            "---\ntitle: Selected title\n---\n# Selected title\n\n- [x] Ship !medium due:2026-09-30\n",
        )
        .unwrap();
        std::fs::write(vault.path().join("Other.md"), "- [ ] Unrelated task\n").unwrap();

        let tasks = scan_tasks(
            &vault.path().to_string_lossy(),
            Some(&selected.to_string_lossy()),
        )
        .unwrap();

        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].note_path, selected.to_string_lossy());
        assert_eq!(tasks[0].note_title, "Selected title");
        assert_eq!(tasks[0].line, 2);
        assert_eq!(tasks[0].text, "Ship");
        assert_eq!(tasks[0].priority.as_deref(), Some("med"));
        assert_eq!(tasks[0].due.as_deref(), Some("2026-09-30"));
        assert!(tasks[0].completed);

        std::fs::write(&selected, "No tasks remain.\n").unwrap();
        assert!(scan_tasks(
            &vault.path().to_string_lossy(),
            Some(&selected.to_string_lossy()),
        )
        .unwrap()
        .is_empty());
    }

    #[test]
    fn task_scan_parses_taskwarrior_style_datetime_due_values() {
        let vault = tempfile::tempdir().unwrap();
        std::fs::write(
            vault.path().join("Tasks.md"),
            "- [ ] Naive due:2026-12-14T15:00\n- [ ] Seconds due:2026-12-15T09:30:00\n- [ ] Zulu due:2026-12-16T18:00Z\n- [ ] Offset due:2026-12-17T09:30:00+09:00\n- [ ] Compact offset due:2026-12-18T09:30+0900\n",
        )
        .unwrap();

        let tasks = scan_tasks(&vault.path().to_string_lossy(), None).unwrap();
        let dues: Vec<Option<&str>> = tasks.iter().map(|task| task.due.as_deref()).collect();
        assert_eq!(
            dues,
            [
                Some("2026-12-14T15:00"),
                Some("2026-12-15T09:30:00"),
                Some("2026-12-16T18:00Z"),
                Some("2026-12-17T09:30:00+09:00"),
                Some("2026-12-18T09:30+0900"),
            ]
        );
        assert_eq!(tasks[0].text, "Naive");
    }

    #[test]
    fn set_due_on_line_replaces_datetime_due_values() {
        assert_eq!(
            set_due_on_line("- [ ] Ship due:2026-12-14T15:00", Some("2026-12-20")),
            "- [ ] Ship due:2026-12-20"
        );
        assert_eq!(
            set_due_on_line("- [ ] Ship due:2026-12-14", Some("2026-12-20T09:30")),
            "- [ ] Ship due:2026-12-20T09:30"
        );
        assert_eq!(
            set_due_on_line("- [ ] Ship due:2026-12-14T15:00+09:00", None),
            "- [ ] Ship"
        );
    }

    #[test]
    fn task_scan_parses_recur_values_and_strips_the_token_from_text() {
        let body = "- [ ] Water due:2026-12-14 recur:weekly until:2027-01-14\n- [ ] Gym recur:monthly\n- [ ] Bad recur:banana due:2026-12-14T15:00\n- [ ] Caps UNTIL:2027-01-14 due:2026-12-14\n";
        let tasks = parse_note_tasks("A.md", "A", body);
        assert_eq!(tasks.len(), 4);
        assert_eq!(tasks[0].recur.as_deref(), Some("weekly"));
        assert_eq!(tasks[0].text, "Water");
        assert_eq!(tasks[1].recur.as_deref(), Some("monthly"));
        assert_eq!(tasks[1].due, None);
        assert_eq!(tasks[2].recur, None);
        assert_eq!(tasks[2].text, "Bad");
        assert_eq!(tasks[3].text, "Caps");
    }

    #[test]
    fn next_recurring_line_advances_by_interval_and_skips_the_past() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        assert_eq!(
            next_recurring_line("- [x] Water due:2026-12-20 recur:weekly", today, midnight())
                .as_deref(),
            Some("- [ ] Water due:2026-12-27 recur:weekly")
        );
        assert_eq!(
            next_recurring_line("- [x] Water due:2026-11-30 recur:weekly", today, midnight())
                .as_deref(),
            Some("- [ ] Water due:2026-12-21 recur:weekly")
        );
        assert_eq!(
            next_recurring_line(
                "- [x] Gym due:2026-12-13T15:00 recur:daily",
                today,
                NaiveTime::from_hms_opt(10, 0, 0).unwrap()
            )
            .as_deref(),
            Some("- [ ] Gym due:2026-12-14T15:00 recur:daily")
        );
        assert_eq!(
            next_recurring_line("- [x] No due recur:monthly", today, midnight()).as_deref(),
            Some("- [ ] No due recur:monthly due:2027-01-14")
        );
    }

    #[test]
    fn next_recurring_line_clamps_month_and_leap_day() {
        let today = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        assert_eq!(
            next_recurring_line("- [x] Rent due:2026-01-31 recur:monthly", today, midnight())
                .as_deref(),
            Some("- [ ] Rent due:2026-02-28 recur:monthly")
        );
        let today = NaiveDate::from_ymd_opt(2028, 1, 1).unwrap();
        assert_eq!(
            next_recurring_line("- [x] Leap due:2028-02-29 recur:yearly", today, midnight())
                .as_deref(),
            Some("- [ ] Leap due:2029-02-28 recur:yearly")
        );
    }

    #[test]
    fn next_recurring_line_respects_until_and_requires_recur() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        assert_eq!(
            next_recurring_line(
                "- [x] Water due:2026-12-20 recur:weekly until:2026-12-26",
                today,
                midnight()
            ),
            None
        );
        assert_eq!(
            next_recurring_line(
                "- [x] Water due:2026-12-20 recur:weekly UNTIL:2026-12-26",
                today,
                midnight()
            ),
            None
        );
        assert_eq!(
            next_recurring_line(
                "- [x] Water due:2026-12-20 recur:weekly until:2026-12-27",
                today,
                midnight()
            )
            .as_deref(),
            Some("- [ ] Water due:2026-12-27 recur:weekly until:2026-12-27")
        );
        assert_eq!(
            next_recurring_line("- [x] Plain due:2026-12-20", today, midnight()),
            None
        );
    }

    #[test]
    fn set_recur_on_line_replaces_and_clears_the_token() {
        assert_eq!(
            set_recur_on_line("- [ ] Water due:2026-12-14 recur:daily", Some("weekly")),
            "- [ ] Water due:2026-12-14 recur:weekly"
        );
        assert_eq!(
            set_recur_on_line("- [ ] Water", Some("monthly")),
            "- [ ] Water recur:monthly"
        );
        assert_eq!(
            set_recur_on_line("- [ ] Water recur:daily", None),
            "- [ ] Water"
        );
        assert_eq!(
            set_recur_on_line("- [ ] Water recur:banana", Some("daily")),
            "- [ ] Water recur:daily"
        );
    }

    #[test]
    fn removing_spawned_recurring_line_only_deletes_the_unmodified_next_occurrence() {
        let mut lines = vec![
            "- [ ] Water due:2026-12-20 recur:weekly".to_string(),
            "- [ ] Water due:2026-12-27 recur:weekly".to_string(),
            "- [ ] Other".to_string(),
        ];
        remove_spawned_recurring_line(&mut lines, 0);
        assert_eq!(
            lines,
            ["- [ ] Water due:2026-12-20 recur:weekly", "- [ ] Other",]
        );

        let mut edited = vec![
            "- [ ] Water due:2026-12-20 recur:weekly".to_string(),
            "- [ ] Water plants due:2026-12-27 recur:weekly".to_string(),
        ];
        remove_spawned_recurring_line(&mut edited, 0);
        assert_eq!(edited.len(), 2);
    }

    #[test]
    fn reconcile_spawns_next_occurrence_when_editor_checks_a_recurring_task() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let old_body = "- [ ] Water due:2026-12-20 recur:weekly\n- [ ] Other\n";
        let new_body = "- [x] Water due:2026-12-20 recur:weekly\n- [ ] Other\n";
        assert_eq!(
            reconcile_recurring_tasks(old_body, new_body, today, midnight()),
            "- [x] Water due:2026-12-20 recur:weekly\n- [ ] Water due:2026-12-27 recur:weekly\n- [ ] Other\n"
        );
    }

    #[test]
    fn reconcile_removes_spawned_occurrence_when_editor_unchecks() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let old_body =
            "- [x] Water due:2026-12-20 recur:weekly\n- [ ] Water due:2026-12-27 recur:weekly\n";
        let new_body =
            "- [ ] Water due:2026-12-20 recur:weekly\n- [ ] Water due:2026-12-27 recur:weekly\n";
        assert_eq!(
            reconcile_recurring_tasks(old_body, new_body, today, midnight()),
            "- [ ] Water due:2026-12-20 recur:weekly\n"
        );
    }

    #[test]
    fn reconcile_keeps_edited_spawn_and_unchanged_bodies() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let old_body = "- [x] Water due:2026-12-20 recur:weekly\n- [ ] Water plants due:2026-12-27 recur:weekly\n";
        let new_body = "- [ ] Water due:2026-12-20 recur:weekly\n- [ ] Water plants due:2026-12-27 recur:weekly\n";
        assert_eq!(
            reconcile_recurring_tasks(old_body, new_body, today, midnight()),
            new_body
        );

        let unchanged = "- [ ] Water due:2026-12-20 recur:weekly\n";
        assert_eq!(
            reconcile_recurring_tasks(unchanged, unchanged, today, midnight()),
            unchanged
        );
    }

    #[test]
    fn next_recurring_line_keeps_anchor_day_and_leap_day_when_skipping() {
        let today = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
        assert_eq!(
            next_recurring_line("- [x] Rent due:2026-01-31 recur:monthly", today, midnight())
                .as_deref(),
            Some("- [ ] Rent due:2026-03-31 recur:monthly")
        );
        let today = NaiveDate::from_ymd_opt(2032, 1, 1).unwrap();
        assert_eq!(
            next_recurring_line("- [x] Leap due:2028-02-29 recur:yearly", today, midnight())
                .as_deref(),
            Some("- [ ] Leap due:2032-02-29 recur:yearly")
        );
    }

    #[test]
    fn next_recurring_line_compares_datetime_against_now_time() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let line = "- [x] Gym due:2026-12-13T15:00 recur:daily";
        assert_eq!(
            next_recurring_line(line, today, NaiveTime::from_hms_opt(10, 0, 0).unwrap()).as_deref(),
            Some("- [ ] Gym due:2026-12-14T15:00 recur:daily")
        );
        assert_eq!(
            next_recurring_line(line, today, NaiveTime::from_hms_opt(16, 0, 0).unwrap()).as_deref(),
            Some("- [ ] Gym due:2026-12-15T15:00 recur:daily")
        );
    }

    #[test]
    fn clearing_recurrence_removes_until_and_until_can_be_set() {
        assert_eq!(
            set_recur_on_line("- [ ] Water recur:daily until:2026-12-31", None),
            "- [ ] Water"
        );
        assert_eq!(
            set_until_on_line("- [ ] Water recur:daily", Some("2026-12-31")),
            "- [ ] Water recur:daily until:2026-12-31"
        );
        assert_eq!(
            set_until_on_line("- [ ] Water recur:daily until:2026-12-31", None),
            "- [ ] Water recur:daily"
        );
    }

    #[test]
    fn task_scan_supports_more_list_markers_and_ignores_code_and_urls() {
        let body = concat!(
            "- [ ] Check `due:2026-01-01` and https://example.com/due:2026-02-02 due:2026-12-14 !high recur:weekly until:2027-01-14\n",
            "+ [ ] Plus task\n",
            "2. [ ] Ordered task\n",
            "> - [ ] Quoted task\n",
            "- [ ] Invalid due:2026-99-99\n",
            "- [ ] Caps DUE:2026-12-15\n",
        );
        let tasks = parse_note_tasks("A.md", "A", body);
        assert_eq!(tasks.len(), 6);
        assert_eq!(
            tasks[0].text,
            "Check `due:2026-01-01` and https://example.com/due:2026-02-02"
        );
        assert_eq!(tasks[0].due.as_deref(), Some("2026-12-14"));
        assert_eq!(tasks[0].priority.as_deref(), Some("high"));
        assert_eq!(tasks[0].recur.as_deref(), Some("weekly"));
        assert_eq!(tasks[0].until.as_deref(), Some("2027-01-14"));
        assert_eq!(tasks[1].text, "Plus task");
        assert_eq!(tasks[2].text, "Ordered task");
        assert_eq!(tasks[3].text, "Quoted task");
        assert_eq!(tasks[4].due, None);
        assert_eq!(tasks[4].text, "Invalid due:2026-99-99");
        assert_eq!(tasks[5].due.as_deref(), Some("2026-12-15"));
    }

    #[test]
    fn due_value_validation_rejects_impossible_dates_and_times() {
        assert!(is_valid_due_value("2026-12-14"));
        assert!(is_valid_due_value("2026-12-14T15:00"));
        assert!(is_valid_due_value("2026-12-14t15:00:30z"));
        assert!(is_valid_due_value("2026-12-14T15:00+09:00"));
        assert!(!is_valid_due_value("2026-99-99"));
        assert!(!is_valid_due_value("2026-12-14T25:00"));
        assert!(!is_valid_due_value("2026-12-14T15:99"));
        assert!(!is_valid_due_value("2026-12-14T15:00+25:00"));
    }

    #[test]
    fn delayed_uncheck_still_removes_spawned_occurrence() {
        let mut lines = vec![
            "- [x] Water due:2026-11-30 recur:weekly".to_string(),
            "- [ ] Water due:2026-12-14 recur:weekly".to_string(),
        ];
        remove_spawned_recurring_line(&mut lines, 0);
        assert_eq!(lines, ["- [x] Water due:2026-11-30 recur:weekly"]);
    }

    #[test]
    fn due_notification_scan_only_returns_open_datetime_tasks() {
        let vault = tempfile::tempdir().unwrap();
        std::fs::write(
            vault.path().join("Tasks.md"),
            "- [ ] Naive due:2026-12-14T15:00\n- [ ] Date only due:2026-12-14\n- [x] Done due:2026-12-14T16:00\n- [ ] Code `due:2026-12-14T17:00`\n",
        )
        .unwrap();
        std::fs::write(vault.path().join("Plain.md"), "Nothing due here.\n").unwrap();
        let tasks = scan_due_task_notifications(&vault.path().to_string_lossy()).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].text, "Naive");
        assert_eq!(tasks[0].due.as_deref(), Some("2026-12-14T15:00"));
    }

    #[test]
    fn targeted_task_scan_rejects_notes_outside_the_active_vault() {
        let root = tempfile::tempdir().unwrap();
        let vault = root.path().join("vault");
        std::fs::create_dir(&vault).unwrap();
        let outside = root.path().join("Outside.md");
        std::fs::write(&outside, "- [ ] Outside task\n").unwrap();

        assert!(scan_tasks(&vault.to_string_lossy(), Some(&outside.to_string_lossy())).is_err());
    }
}

fn toggle_checkbox_line(line: &str, done: bool) -> String {
    let mut s = line.to_string();
    if done {
        if let Some(pos) = s.find("[ ]") {
            s.replace_range(pos..pos + 3, "[x]");
        }
    } else {
        for marker in ["[x]", "[X]"] {
            if let Some(pos) = s.find(marker) {
                s.replace_range(pos..pos + 3, "[ ]");
                break;
            }
        }
    }
    s
}

fn last_day_of_month(year: i32, month: u32) -> Option<u32> {
    use chrono::Datelike;
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let first_next = chrono::NaiveDate::from_ymd_opt(next_year, next_month, 1)?;
    Some(first_next.pred_opt()?.day())
}

/// The `step`-th occurrence after `base`. Monthly/yearly occurrences keep the
/// original day-of-month (clamped only when that month is shorter), so Jan 31
/// skips to Mar 31 instead of drifting to Mar 28.
fn recurring_date(base: chrono::NaiveDate, recur: &str, step: u32) -> Option<chrono::NaiveDate> {
    use chrono::{Datelike, Months};
    if step == 0 {
        return Some(base);
    }
    match recur {
        "daily" => base.checked_add_days(chrono::Days::new(u64::from(step))),
        "weekly" => base.checked_add_days(chrono::Days::new(u64::from(step).checked_mul(7)?)),
        "monthly" | "yearly" => {
            let months = if recur == "monthly" {
                step
            } else {
                step.checked_mul(12)?
            };
            let first = chrono::NaiveDate::from_ymd_opt(base.year(), base.month(), 1)?;
            let target = first.checked_add_months(Months::new(months))?;
            let day = base
                .day()
                .min(last_day_of_month(target.year(), target.month())?);
            chrono::NaiveDate::from_ymd_opt(target.year(), target.month(), day)
        }
        _ => None,
    }
}

fn due_time_suffix(suffix: &str) -> Option<chrono::NaiveTime> {
    let rest = suffix
        .strip_prefix('T')
        .or_else(|| suffix.strip_prefix('t'))?;
    let zone_at = rest.find(['Z', 'z', '+', '-']);
    let time_part = &rest[..zone_at.unwrap_or(rest.len())];
    let format = match time_part.len() {
        5 => "%H:%M",
        8 => "%H:%M:%S",
        _ => return None,
    };
    chrono::NaiveTime::parse_from_str(time_part, format).ok()
}

/// Build the next occurrence line for a just-completed recurring task, or None
/// when the task does not recur or its `until:` end date has passed. The next
/// due date advances from the previous due date until it is in the future
/// (missed occurrences are skipped, never back-filled); a task without a due
/// date starts from today. Any time/zone suffix on the old due value is kept.
fn next_recurring_line(
    line: &str,
    today: chrono::NaiveDate,
    now_time: chrono::NaiveTime,
) -> Option<String> {
    let masked = task_mask(line);
    let recur_captures = RECUR_RE.captures(&masked)?;
    let recur = recur_captures[1].to_lowercase();

    let due_captures = DUE_RE.captures(&masked);
    let (base_date, suffix) = match due_captures.as_ref() {
        Some(captures) => {
            let full = &captures[1];
            if !is_valid_due_value(full) {
                return None;
            }
            (
                chrono::NaiveDate::parse_from_str(&full[..10], "%Y-%m-%d").ok()?,
                full[10..].to_string(),
            )
        }
        None => (today, String::new()),
    };

    let due_time = due_time_suffix(&suffix);
    let mut step: u32 = 1;
    let mut attempts = 0;
    let mut candidate = recurring_date(base_date, &recur, step)?;
    loop {
        let future = if candidate > today {
            true
        } else if candidate < today {
            false
        } else if let Some(time) = due_time {
            time > now_time
        } else {
            false
        };
        if future {
            break;
        }
        step = step.checked_add(1)?;
        attempts += 1;
        if attempts > 100_000 {
            return None;
        }
        candidate = recurring_date(base_date, &recur, step)?;
    }

    if let Some(captures) = UNTIL_RE.captures(&masked) {
        if is_valid_date(&captures[1]) {
            let until = chrono::NaiveDate::parse_from_str(&captures[1], "%Y-%m-%d").ok()?;
            if candidate > until {
                return None;
            }
        }
    }

    let next_due = format!("{}{}", candidate.format("%Y-%m-%d"), suffix);
    let unchecked = toggle_checkbox_line(line, false);
    Some(if let Some(captures) = due_captures {
        let full = captures.get(0)?;
        format!(
            "{}due:{}{}",
            &unchecked[..full.start()],
            next_due,
            &unchecked[full.end()..]
        )
    } else {
        format!("{} due:{}", unchecked.trim_end(), next_due)
    })
}

/// Whether `candidate_line` is exactly the next occurrence spawned for
/// `previous_line`, even when the task is unchecked on a later day. The line
/// must match apart from the checkbox/due date and the due date must follow
/// the recurrence from the original due date.
fn is_spawned_recurring_line(previous_line: &str, candidate_line: &str) -> bool {
    let unchecked = toggle_checkbox_line(previous_line, false);
    let Some(old_task) = parse_task_line("", "", 0, &unchecked) else {
        return false;
    };
    let Some(recur) = old_task.recur.as_deref() else {
        return false;
    };
    let Some(next_task) = parse_task_line("", "", 0, candidate_line) else {
        return false;
    };
    if next_task.completed
        || next_task.recur != old_task.recur
        || next_task.until != old_task.until
        || next_task.priority != old_task.priority
        || next_task.text != old_task.text
    {
        return false;
    }
    let Some(candidate_due) = next_task.due.as_deref() else {
        return false;
    };
    if candidate_due.len() < 10 || !is_valid_due_value(candidate_due) {
        return false;
    }
    let old_due = old_task.due.as_deref();
    let expected_suffix = old_due.map(|due| &due[10..]).unwrap_or("");
    if &candidate_due[10..] != expected_suffix {
        return false;
    }
    let Ok(candidate_date) = chrono::NaiveDate::parse_from_str(&candidate_due[..10], "%Y-%m-%d")
    else {
        return false;
    };
    if let Some(old_due) = old_due {
        if !is_valid_due_value(old_due) {
            return false;
        }
        let Ok(base_date) = chrono::NaiveDate::parse_from_str(&old_due[..10], "%Y-%m-%d") else {
            return false;
        };
        if candidate_date <= base_date {
            return false;
        }
        let mut step: u32 = 1;
        let mut matches = false;
        while step <= 100_000 {
            let Some(date) = recurring_date(base_date, recur, step) else {
                break;
            };
            if date == candidate_date {
                matches = true;
                break;
            }
            if date > candidate_date {
                break;
            }
            step += 1;
        }
        if !matches {
            return false;
        }
        if let Some(until) = old_task
            .until
            .as_deref()
            .and_then(|value| chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
        {
            if candidate_date > until {
                return false;
            }
        }
    }
    let expected = if old_due.is_some() {
        let masked = task_mask(&unchecked);
        let Some(full) = DUE_RE.captures_iter(&masked).find_map(|captures| {
            let full = captures.get(0)?;
            is_valid_due_value(&captures[1]).then_some(full)
        }) else {
            return false;
        };
        format!(
            "{}due:{}{}",
            &unchecked[..full.start()],
            candidate_due,
            &unchecked[full.end()..]
        )
    } else {
        format!("{} due:{}", unchecked.trim_end(), candidate_due)
    };
    expected == candidate_line
}

/// Apply recurring-task transitions detected between two note bodies: checking
/// a recurring task in the editor spawns its next occurrence right after it,
/// and unchecking removes a still-unmodified spawned occurrence. Tasks whose
/// text or metadata changed alongside the checkbox are left alone.
fn reconcile_recurring_tasks(
    old_body: &str,
    new_body: &str,
    today: chrono::NaiveDate,
    now_time: chrono::NaiveTime,
) -> String {
    if !old_body
        .as_bytes()
        .windows(6)
        .any(|window| window.eq_ignore_ascii_case(b"recur:"))
    {
        return new_body.to_string();
    }
    let old_tasks = parse_note_tasks("", "", old_body);
    if old_tasks.iter().all(|task| task.recur.is_none()) {
        return new_body.to_string();
    }
    let new_tasks = parse_note_tasks("", "", new_body);
    let mut lines: Vec<String> = new_body.lines().map(|line| line.to_string()).collect();
    let trailing_newline = new_body.ends_with('\n');

    enum RecurOp {
        Insert { at: usize, line: String },
        Remove { at: usize },
    }
    impl RecurOp {
        fn at(&self) -> usize {
            match self {
                Self::Insert { at, .. } | Self::Remove { at } => *at,
            }
        }
    }
    let mut used = vec![false; new_tasks.len()];
    let mut ops: Vec<RecurOp> = Vec::new();
    for old in &old_tasks {
        if old.recur.is_none() {
            continue;
        }
        let Some((new_idx, new_task)) = new_tasks.iter().enumerate().find(|(index, task)| {
            !used[*index]
                && task.text == old.text
                && task.due == old.due
                && task.recur == old.recur
                && task.until == old.until
                && task.priority == old.priority
        }) else {
            continue;
        };
        used[new_idx] = true;
        if old.completed == new_task.completed {
            continue;
        }
        if new_task.completed {
            if let Some(next) = next_recurring_line(&old.raw_line, today, now_time) {
                if lines.get(new_task.line + 1) != Some(&next) {
                    ops.push(RecurOp::Insert {
                        at: new_task.line + 1,
                        line: next,
                    });
                }
            }
        } else if let Some(next_line) = lines.get(new_task.line + 1) {
            if is_spawned_recurring_line(&old.raw_line, next_line) {
                ops.push(RecurOp::Remove {
                    at: new_task.line + 1,
                });
            }
        }
    }

    ops.sort_by_key(|op| std::cmp::Reverse(op.at()));
    for op in ops {
        match op {
            RecurOp::Insert { at, line } => {
                lines.insert(at, line);
            }
            RecurOp::Remove { at } => {
                lines.remove(at);
            }
        }
    }

    let mut reconciled = lines.join("\n");
    if trailing_newline && !reconciled.ends_with('\n') {
        reconciled.push('\n');
    }
    reconciled
}

/// Remove the next occurrence spawned for the completed task at `idx`, but
/// only when it is still an unmodified line generated by the recurrence.
fn remove_spawned_recurring_line(lines: &mut Vec<String>, idx: usize) {
    let Some(current) = lines.get(idx).cloned() else {
        return;
    };
    let Some(next) = lines.get(idx + 1).cloned() else {
        return;
    };
    if is_spawned_recurring_line(&current, &next) {
        lines.remove(idx + 1);
    }
}

fn set_recur_on_line(line: &str, recur: Option<&str>) -> String {
    let patterns: &[&regex::Regex] = if recur.is_none() {
        &[&SET_RECUR_RE, &SET_UNTIL_RE]
    } else {
        &[&SET_RECUR_RE]
    };
    let stripped = strip_task_tokens(line, patterns);
    match recur {
        Some(value) => format!("{} recur:{}", stripped, value),
        None => stripped,
    }
}

fn set_until_on_line(line: &str, until: Option<&str>) -> String {
    let stripped = strip_task_tokens(line, &[&SET_UNTIL_RE]);
    match until {
        Some(value) => format!("{} until:{}", stripped, value),
        None => stripped,
    }
}

async fn mutate_task_line<F>(
    state: &AppState,
    vault_path: &str,
    note_path: &str,
    line: usize,
    raw_line: &str,
    transform: F,
) -> Result<(), String>
where
    F: FnOnce(&str) -> String + Send,
{
    let search = state.vault_snapshot(vault_path)?;
    let _write_guard = state.note_save.lock().await;
    let NoteContent {
        meta,
        content: body,
        raw,
        ..
    } = operations::read_vault_note(vault_path, note_path)?;
    let mut lines: Vec<String> = body.lines().map(|l| l.to_string()).collect();
    let idx = if lines.get(line).map(|l| *l == raw_line).unwrap_or(false) {
        line
    } else {
        lines
            .iter()
            .position(|l| *l == raw_line)
            .ok_or("Task line not found (note changed)")?
    };

    let updated = transform(&lines[idx]);
    if updated == lines[idx] {
        return Ok(());
    }
    lines[idx] = updated;
    let mut new_body = lines.join("\n");
    if body.ends_with('\n') && !new_body.ends_with('\n') {
        new_body.push('\n');
    }
    if operations::save_note(vault_path, note_path, &meta, &new_body, &raw)?.is_some() {
        index_note_bg(search, note_path);
    }
    Ok(())
}

#[tauri::command]
pub async fn set_task_done(
    state: State<'_, AppState>,
    vault_path: String,
    note_path: String,
    line: usize,
    raw_line: String,
    done: bool,
) -> Result<(), String> {
    let search = state.vault_snapshot(&vault_path)?;
    let _write_guard = state.note_save.lock().await;
    let NoteContent {
        meta,
        content: body,
        raw,
        ..
    } = operations::read_vault_note(&vault_path, &note_path)?;
    let mut lines: Vec<String> = body.lines().map(|l| l.to_string()).collect();
    // Verify the expected line; if the note drifted, fall back to the first exact match.
    let idx = if lines.get(line).map(|l| *l == raw_line).unwrap_or(false) {
        line
    } else {
        lines
            .iter()
            .position(|l| *l == raw_line)
            .ok_or("Task line not found (note changed)")?
    };

    let toggled = toggle_checkbox_line(&lines[idx], done);
    if toggled == lines[idx] {
        return Ok(()); // already in the desired state
    }
    lines[idx] = toggled;
    if done {
        let now = chrono::Local::now();
        if let Some(next_line) =
            next_recurring_line(&lines[idx].clone(), now.date_naive(), now.time())
        {
            lines.insert(idx + 1, next_line);
        }
    } else {
        remove_spawned_recurring_line(&mut lines, idx);
    }
    let mut new_body = lines.join("\n");
    if body.ends_with('\n') && !new_body.ends_with('\n') {
        new_body.push('\n');
    }
    if operations::save_note(&vault_path, &note_path, &meta, &new_body, &raw)?.is_some() {
        index_note_bg(search, &note_path);
    }
    Ok(())
}

#[tauri::command]
pub async fn set_task_recur(
    state: State<'_, AppState>,
    vault_path: String,
    note_path: String,
    line: usize,
    raw_line: String,
    recur: Option<String>,
) -> Result<(), String> {
    // Validate value; None/empty clears the recurrence (and any repeat-until).
    let recur_val: Option<String> = match recur.as_deref() {
        None | Some("") => None,
        Some(value @ ("daily" | "weekly" | "monthly" | "yearly")) => Some(value.to_string()),
        Some(_) => return Err("Invalid recurrence".to_string()),
    };
    mutate_task_line(
        &state,
        &vault_path,
        &note_path,
        line,
        &raw_line,
        move |line| set_recur_on_line(line, recur_val.as_deref()),
    )
    .await
}

#[tauri::command]
pub async fn set_task_until(
    state: State<'_, AppState>,
    vault_path: String,
    note_path: String,
    line: usize,
    raw_line: String,
    until: Option<String>,
) -> Result<(), String> {
    let until_val: Option<String> = match until.as_deref() {
        None | Some("") => None,
        Some(value) if is_valid_date(value) => Some(value.to_string()),
        Some(_) => return Err("Invalid repeat-until date".to_string()),
    };
    mutate_task_line(
        &state,
        &vault_path,
        &note_path,
        line,
        &raw_line,
        move |line| set_until_on_line(line, until_val.as_deref()),
    )
    .await
}

fn set_priority_on_line(line: &str, priority: Option<&str>) -> String {
    let stripped = strip_task_tokens(line, &[&SET_PRIORITY_RE]);
    match priority {
        Some(p) => format!("{} !{}", stripped, p),
        None => stripped,
    }
}

#[tauri::command]
pub async fn set_task_priority(
    state: State<'_, AppState>,
    vault_path: String,
    note_path: String,
    line: usize,
    raw_line: String,
    priority: Option<String>,
) -> Result<(), String> {
    // Normalize/validate priority ("medium" -> "med"); None clears it.
    let prio: Option<String> = match priority.as_deref() {
        None | Some("") | Some("none") => None,
        Some("high") => Some("high".to_string()),
        Some("med") | Some("medium") => Some("med".to_string()),
        Some("low") => Some("low".to_string()),
        Some(_) => return Err("Invalid priority".to_string()),
    };
    mutate_task_line(
        &state,
        &vault_path,
        &note_path,
        line,
        &raw_line,
        move |line| set_priority_on_line(line, prio.as_deref()),
    )
    .await
}

fn set_due_on_line(line: &str, due: Option<&str>) -> String {
    let stripped = strip_task_tokens(line, &[&SET_DUE_RE]);
    match due {
        Some(d) => format!("{} due:{}", stripped, d),
        None => stripped,
    }
}

#[tauri::command]
pub async fn set_task_due(
    state: State<'_, AppState>,
    vault_path: String,
    note_path: String,
    line: usize,
    raw_line: String,
    due: Option<String>,
) -> Result<(), String> {
    // Validate format (YYYY-MM-DD or ISO datetime, Taskwarrior-style input);
    // None/empty clears the due date.
    let due_val: Option<String> = match due.as_deref() {
        None | Some("") => None,
        Some(value) if is_valid_due_value(value) => Some(value.to_string()),
        Some(_) => return Err("Invalid due date".to_string()),
    };
    mutate_task_line(
        &state,
        &vault_path,
        &note_path,
        line,
        &raw_line,
        move |line| set_due_on_line(line, due_val.as_deref()),
    )
    .await
}

// ── Search ──

#[tauri::command]
pub async fn search_notes(
    state: State<'_, AppState>,
    query: String,
    limit: Option<usize>,
    offset: Option<usize>,
) -> Result<SearchPage, String> {
    let search = state
        .search_index
        .lock()
        .map_err(|error| error.to_string())?
        .clone()
        .ok_or("Search index not initialized")?;
    tauri::async_runtime::spawn_blocking(move || {
        search.search(&query, limit.unwrap_or(20), offset.unwrap_or(0))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn reindex(state: State<'_, AppState>) -> Result<(), String> {
    let (search, vault_path) = state.active_search()?;
    tauri::async_runtime::spawn_blocking(move || search.rebuild(&vault_path))
        .await
        .map_err(|error| error.to_string())?
}

// ── Trash ──

#[tauri::command]
pub async fn get_trash(state: State<'_, AppState>) -> Result<TrashContents, String> {
    let vault_path = state
        .config
        .lock()
        .map_err(|error| error.to_string())?
        .active_vault
        .clone()
        .ok_or("No active vault")?;
    tauri::async_runtime::spawn_blocking(move || operations::get_trash_contents(&vault_path))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn restore_note(
    state: State<'_, AppState>,
    vault_path: String,
    trash_path: String,
    dest_notebook: Option<String>,
) -> Result<String, String> {
    let search = state.vault_snapshot(&vault_path)?;
    let _write_guard = state.note_save.lock().await;
    let restored = operations::restore_note(&vault_path, &trash_path, dest_notebook.as_deref())?;
    index_note_bg(search, &restored);
    Ok(restored)
}

#[tauri::command]
pub async fn restore_notebook(
    state: State<'_, AppState>,
    vault_path: String,
    trash_path: String,
) -> Result<String, String> {
    let search = state.vault_snapshot(&vault_path)?;
    let _write_guard = state.note_save.lock().await;
    let restored = operations::restore_notebook(&vault_path, &trash_path)?;
    if let Some(search) = search {
        if let Err(error) = search.queue_vault_refresh(&vault_path) {
            log::error!("Failed to queue restored notebook search refresh: {error}");
        }
    }
    Ok(restored)
}

#[tauri::command]
pub async fn permanent_delete(
    state: State<'_, AppState>,
    vault_path: String,
    path: String,
) -> Result<(), String> {
    state.validate_vault(&vault_path)?;
    let _write_guard = state.note_save.lock().await;
    operations::permanent_delete(&vault_path, &path)
}

#[tauri::command]
pub async fn empty_trash(state: State<'_, AppState>, vault_path: String) -> Result<(), String> {
    state.validate_vault(&vault_path)?;
    let _write_guard = state.note_save.lock().await;
    operations::empty_trash(&vault_path)
}

// ── Vault State ──

#[tauri::command]
pub async fn load_vault_state(
    state: State<'_, AppState>,
    vault_path: String,
) -> Result<VaultState, String> {
    if state
        .config
        .lock()
        .map_err(|error| error.to_string())?
        .active_vault
        .as_deref()
        != Some(vault_path.as_str())
    {
        return Err("Vault changed before loading its state".to_string());
    }
    let read_guard = state.note_save.clone().lock_owned().await;
    tauri::async_runtime::spawn_blocking(move || {
        let _read_guard = read_guard;
        operations::load_vault_state(&vault_path)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn save_vault_state(
    state: State<'_, AppState>,
    vault_path: String,
    vault_state: VaultState,
) -> Result<(), String> {
    if state
        .config
        .lock()
        .map_err(|error| error.to_string())?
        .active_vault
        .as_deref()
        != Some(vault_path.as_str())
    {
        return Err("Vault changed before saving its state".to_string());
    }
    // Serialize state writes with the existing vault write queue so concurrent
    // navigation updates cannot finish out of order or race a state read.
    let save_guard = state.note_save.clone().lock_owned().await;
    tauri::async_runtime::spawn_blocking(move || {
        let _save_guard = save_guard;
        operations::save_vault_state(&vault_path, &vault_state)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod vault_state_scope_tests {
    use super::*;
    use futures::FutureExt;

    #[tokio::test]
    async fn queued_state_write_keeps_its_originating_vault() -> Result<(), String> {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        std::fs::create_dir(first.path().join(".helixnotes")).unwrap();
        std::fs::create_dir(second.path().join(".helixnotes")).unwrap();
        let first_path = first.path().to_string_lossy().into_owned();
        let second_path = second.path().to_string_lossy().into_owned();
        let first_state = VaultState {
            sidebar_width: 240.0,
            last_open_note: Some(first.path().join("A.md").to_string_lossy().into_owned()),
            ..VaultState::default()
        };
        let second_state = VaultState {
            sidebar_width: 360.0,
            ..VaultState::default()
        };
        operations::save_vault_state(&second_path, &second_state).unwrap();
        let app = tauri::test::mock_builder()
            .manage(AppState::new(AppConfig {
                active_vault: Some(first_path.clone()),
                ..AppConfig::default()
            }))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let state = app.state::<AppState>();
        let saving_note = state.note_save.lock().await;
        let mut pending = Box::pin(save_vault_state(
            app.state(),
            first_path.clone(),
            first_state.clone(),
        ));
        assert!(pending.as_mut().now_or_never().is_none());
        state
            .config
            .lock()
            .map_err(|error| error.to_string())?
            .active_vault = Some(second_path.clone());
        drop(saving_note);
        pending.await?;

        let saved_first = operations::load_vault_state(&first_path).unwrap();
        assert_eq!(saved_first.sidebar_width, 240.0);
        assert_eq!(saved_first.last_open_note, first_state.last_open_note);
        assert_eq!(
            operations::load_vault_state(&second_path)
                .unwrap()
                .sidebar_width,
            360.0
        );
        assert!(
            save_vault_state(app.state(), first_path.clone(), first_state)
                .await
                .is_err()
        );
        assert!(load_vault_state(app.state(), first_path).await.is_err());
        assert_eq!(
            load_vault_state(app.state(), second_path)
                .await?
                .sidebar_width,
            360.0
        );
        Ok(())
    }
}

// ── Clipboard ──

/// Copy text to the system clipboard through the native backend.
#[cfg(desktop)]
#[tauri::command]
pub fn copy_text_to_clipboard(text: String) -> Result<(), String> {
    let mut clipboard =
        arboard::Clipboard::new().map_err(|e| format!("Clipboard init failed: {}", e))?;
    clipboard
        .set_text(text)
        .map_err(|e| format!("Failed to copy text: {}", e))
}

#[cfg(mobile)]
#[tauri::command]
pub fn copy_text_to_clipboard(_text: String) -> Result<(), String> {
    Err("Text clipboard copy is only supported on desktop".to_string())
}

/// Text and HTML on the system clipboard, read through the native backend.
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct ClipboardContents {
    pub text: Option<String>,
    pub html: Option<String>,
}

/// Read text and HTML from the system clipboard through the native backend.
/// Works around the WebKitGTK clipboard bug where the async `navigator.clipboard`
/// API returns nothing, or only plain text, for content copied from external
/// applications. Each format is optional; a missing one is not an error.
#[cfg(desktop)]
#[tauri::command]
pub async fn read_clipboard_contents() -> Result<ClipboardContents, String> {
    // Reading the clipboard can block while the owning application answers, like the image read below.
    tauri::async_runtime::spawn_blocking(move || {
        let mut clipboard =
            arboard::Clipboard::new().map_err(|e| format!("Clipboard init failed: {}", e))?;
        let text = clipboard.get_text().ok().filter(|text| !text.is_empty());
        let html = clipboard.get().html().ok().filter(|html| !html.is_empty());
        Ok(ClipboardContents { text, html })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(mobile)]
#[tauri::command]
pub async fn read_clipboard_contents() -> Result<ClipboardContents, String> {
    Err("Native clipboard read is only supported on desktop".to_string())
}

/// Read image from system clipboard (bypasses WebKitGTK clipboard bug).
/// Returns PNG bytes as Vec<u8>, or error if no image on clipboard.
#[cfg(desktop)]
#[tauri::command]
pub async fn read_clipboard_image() -> Result<Vec<u8>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut clipboard =
            arboard::Clipboard::new().map_err(|e| format!("Clipboard init failed: {}", e))?;
        let img = clipboard
            .get_image()
            .map_err(|_| "No image on clipboard".to_string())?;
        // Encode RGBA data to PNG
        let mut buf: Vec<u8> = Vec::new();
        {
            let mut encoder = png::Encoder::new(
                std::io::Cursor::new(&mut buf),
                img.width as u32,
                img.height as u32,
            );
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder
                .write_header()
                .map_err(|e| format!("PNG header failed: {}", e))?;
            writer
                .write_image_data(&img.bytes)
                .map_err(|e| format!("PNG encode failed: {}", e))?;
        }
        Ok(buf)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(mobile)]
#[tauri::command]
pub async fn read_clipboard_image() -> Result<Vec<u8>, String> {
    Err("Clipboard image reading not supported on Android".to_string())
}

/// Copy an image file to the system clipboard.
#[cfg(desktop)]
#[tauri::command]
pub async fn copy_image_to_clipboard(app: AppHandle, path: String) -> Result<(), String> {
    ensure_readable_path(&app, Path::new(&path))?;
    tauri::async_runtime::spawn_blocking(move || {
        let data = std::fs::read(&path).map_err(|e| format!("Failed to read image: {}", e))?;
        let img =
            image::load_from_memory(&data).map_err(|e| format!("Failed to decode image: {}", e))?;
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        let img_data = arboard::ImageData {
            width: w as usize,
            height: h as usize,
            bytes: std::borrow::Cow::Owned(rgba.into_raw()),
        };
        let mut clipboard =
            arboard::Clipboard::new().map_err(|e| format!("Clipboard init failed: {}", e))?;
        clipboard
            .set_image(img_data)
            .map_err(|e| format!("Failed to set clipboard image: {}", e))?;
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(mobile)]
#[tauri::command]
pub async fn copy_image_to_clipboard(_app: AppHandle, _path: String) -> Result<(), String> {
    Err("Clipboard image copy not supported on Android".to_string())
}

/// Copy PNG bytes directly to the system clipboard.
#[cfg(desktop)]
#[tauri::command]
pub async fn copy_png_to_clipboard(data: Vec<u8>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let img =
            image::load_from_memory(&data).map_err(|e| format!("Failed to decode image: {}", e))?;
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        let img_data = arboard::ImageData {
            width: w as usize,
            height: h as usize,
            bytes: std::borrow::Cow::Owned(rgba.into_raw()),
        };
        let mut clipboard =
            arboard::Clipboard::new().map_err(|e| format!("Clipboard init failed: {}", e))?;
        clipboard
            .set_image(img_data)
            .map_err(|e| format!("Failed to set clipboard image: {}", e))?;
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(mobile)]
#[tauri::command]
pub async fn copy_png_to_clipboard(_data: Vec<u8>) -> Result<(), String> {
    Err("Clipboard image copy not supported on Android".to_string())
}

// ── Attachments ──

#[tauri::command]
pub async fn save_image(
    state: State<'_, AppState>,
    vault_path: String,
    name: String,
    data: Vec<u8>,
) -> Result<String, String> {
    state.validate_vault(&vault_path)?;
    let write_guard = state.note_save.clone().lock_owned().await;
    tauri::async_runtime::spawn_blocking(move || {
        let _write_guard = write_guard;
        operations::save_image(&vault_path, &name, &data)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn save_attachment(
    state: State<'_, AppState>,
    vault_path: String,
    name: String,
    data: Vec<u8>,
) -> Result<String, String> {
    state.validate_vault(&vault_path)?;
    let write_guard = state.note_save.clone().lock_owned().await;
    tauri::async_runtime::spawn_blocking(move || {
        let _write_guard = write_guard;
        operations::save_attachment(&vault_path, &name, &data)
    })
    .await
    .map_err(|error| error.to_string())?
}

// ── Notebook Icons ──

#[tauri::command]
pub async fn get_notebook_icons(
    state: State<'_, AppState>,
    vault_path: String,
) -> Result<std::collections::HashMap<String, String>, String> {
    state.validate_vault(&vault_path)?;
    tauri::async_runtime::spawn_blocking(move || operations::load_notebook_icons(&vault_path))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn set_notebook_icon(
    state: State<'_, AppState>,
    vault_path: String,
    notebook_relative: String,
    icon_relative: Option<String>,
) -> Result<(), String> {
    state.validate_vault(&vault_path)?;
    let write_guard = state.note_save.clone().lock_owned().await;
    tauri::async_runtime::spawn_blocking(move || {
        let _write_guard = write_guard;
        operations::set_notebook_icon(&vault_path, &notebook_relative, icon_relative.as_deref())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn import_notebook_icon(
    state: State<'_, AppState>,
    vault_path: String,
    notebook_relative: String,
    name: String,
    data: Vec<u8>,
) -> Result<String, String> {
    state.validate_vault(&vault_path)?;
    let write_guard = state.note_save.clone().lock_owned().await;
    tauri::async_runtime::spawn_blocking(move || {
        let _write_guard = write_guard;
        operations::import_notebook_icon(&vault_path, &notebook_relative, &name, &data)
    })
    .await
    .map_err(|error| error.to_string())?
}

// ── Tag Styles ──

#[tauri::command]
pub async fn get_tag_styles(
    state: State<'_, AppState>,
    vault_path: String,
) -> Result<std::collections::HashMap<String, crate::types::TagStyle>, String> {
    state.validate_vault(&vault_path)?;
    tauri::async_runtime::spawn_blocking(move || operations::load_tag_styles(&vault_path))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn set_tag_style(
    state: State<'_, AppState>,
    vault_path: String,
    tag: String,
    change: TagStyleChange,
) -> Result<Option<TagStyle>, String> {
    state.validate_vault(&vault_path)?;
    let write_guard = state.note_save.clone().lock_owned().await;
    tauri::async_runtime::spawn_blocking(move || {
        let _write_guard = write_guard;
        operations::patch_tag_style(&vault_path, &tag, change)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn import_tag_icon(
    state: State<'_, AppState>,
    vault_path: String,
    tag: String,
    name: String,
    data: Vec<u8>,
) -> Result<TagStyle, String> {
    state.validate_vault(&vault_path)?;
    let write_guard = state.note_save.clone().lock_owned().await;
    tauri::async_runtime::spawn_blocking(move || {
        let _write_guard = write_guard;
        operations::import_tag_icon(&vault_path, &tag, &name, &data)
    })
    .await
    .map_err(|error| error.to_string())?
}

// ── General Settings ──

#[cfg(test)]
mod editor_mode_tests;

fn persist_new_note_editor_mode(
    config: &mut AppConfig,
    mode: NewNoteEditorMode,
    path: &Path,
) -> Result<(), String> {
    let mut next = config.clone();
    next.new_note_editor_mode = Some(mode);
    next.new_notes_in_source_mode = mode != NewNoteEditorMode::Rich;
    save_app_config_to(&next, path)?;
    *config = next;
    Ok(())
}

#[tauri::command]
pub fn set_new_note_editor_mode(
    state: State<'_, AppState>,
    mode: NewNoteEditorMode,
) -> Result<(), String> {
    let mut config = state.config.lock().map_err(|error| error.to_string())?;
    persist_new_note_editor_mode(&mut config, mode, &app_config_path()?)
}

#[tauri::command]
pub fn set_typewriter_scrolling(state: State<'_, AppState>, enabled: bool) -> Result<(), String> {
    let mut config = state.config.lock().map_err(|error| error.to_string())?;
    let mut next = config.clone();
    next.typewriter_scrolling = enabled;
    save_app_config(&next)?;
    *config = next;
    Ok(())
}

/// Dictionary names for the native spell checker, from the system languages in order of
/// preference: `en-US` and `de_DE.UTF-8` become `en_US` and `de_DE`. English is always offered.
#[cfg(any(target_os = "linux", test))]
fn spellcheck_languages(locales: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut languages: Vec<String> = Vec::new();
    for locale in locales.into_iter().chain(["en-US".to_string()]) {
        let tag = locale.split(['.', '@']).next().unwrap_or_default();
        let mut parts = tag.split(['-', '_']);
        let language = parts.next().unwrap_or_default().to_ascii_lowercase();
        if !(2..=3).contains(&language.len()) || !language.bytes().all(|b| b.is_ascii_lowercase()) {
            continue;
        }
        let region = parts
            .find(|part| part.len() == 2 && part.bytes().all(|b| b.is_ascii_alphabetic()))
            .map(str::to_ascii_uppercase);
        let name = match region {
            Some(region) => format!("{language}_{region}"),
            None => language,
        };
        if !languages.contains(&name) {
            languages.push(name);
        }
    }
    languages
}

/// WebKitGTK ignores the `spellcheck` attribute until spell checking is enabled on the web
/// context and given languages. The other platforms' webviews need no setup.
#[cfg(target_os = "linux")]
pub fn apply_native_spellcheck(webview: &tauri::Webview, enabled: bool) {
    use webkit2gtk::{WebContextExt, WebViewExt};
    let languages = spellcheck_languages(sys_locale::get_locales());
    let result = webview.with_webview(move |platform| {
        let Some(context) = platform.inner().context() else {
            return;
        };
        if enabled {
            let languages: Vec<&str> = languages.iter().map(String::as_str).collect();
            context.set_spell_checking_languages(&languages);
        }
        context.set_spell_checking_enabled(enabled);
    });
    if let Err(error) = result {
        log::warn!("Could not configure spell checking: {error}");
    }
}

#[tauri::command]
pub fn set_spellcheck(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), String> {
    {
        let mut config = state.config.lock().map_err(|error| error.to_string())?;
        let mut next = config.clone();
        next.spellcheck = enabled;
        save_app_config(&next)?;
        *config = next;
    }
    #[cfg(target_os = "linux")]
    for window in app.webview_windows().values() {
        apply_native_spellcheck(window.as_ref(), enabled);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = app;
    Ok(())
}

#[cfg(test)]
mod spellcheck_tests {
    use super::spellcheck_languages;

    #[test]
    fn system_locales_become_dictionary_names_with_english_last() {
        let locales = ["de-DE", "pt_BR.UTF-8", "zh-Hans-CN", "fr", "C", "de-DE", ""];
        assert_eq!(
            spellcheck_languages(locales.map(String::from)),
            ["de_DE", "pt_BR", "zh_CN", "fr", "en_US"]
        );
        assert_eq!(spellcheck_languages(["en_US".to_string()]), ["en_US"]);
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn set_general_settings(
    state: State<'_, AppState>,
    compact_notes: bool,
    time_format: String,
    week_start: String,
    daily_title_format: String,
    gpu_acceleration: bool,
    autostart: bool,
    pdf_preview: bool,
    pdf_height: u32,
    title_mode: String,
    hide_title_in_body: bool,
    show_line_numbers: bool,
    show_link_arrows: bool,
    default_view_mode: bool,
    new_notes_in_source_mode: bool,
    show_tray_icon: bool,
    close_to_tray: bool,
    enable_wiki_links: bool,
    show_note_dates: bool,
    show_note_switcher: bool,
    startup_view: StartupView,
    restore_last_session: bool,
    show_all_notes: bool,
    show_quick_access: bool,
    show_tasks: bool,
    show_daily_notes: bool,
    show_trash: bool,
) -> Result<(), String> {
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    config.compact_notes = compact_notes;
    config.show_note_dates = show_note_dates;
    config.show_note_switcher = show_note_switcher;
    config.startup_view = startup_view;
    config.restore_last_session = restore_last_session;
    config.show_all_notes = show_all_notes;
    config.show_quick_access = show_quick_access;
    config.show_tasks = show_tasks;
    config.show_daily_notes = show_daily_notes;
    config.show_trash = show_trash;
    config.time_format = time_format;
    config.week_start = week_start;
    config.daily_title_format = daily_title_format;
    config.gpu_acceleration = gpu_acceleration;
    config.autostart = autostart;
    config.pdf_preview = pdf_preview;
    config.pdf_height = pdf_height;
    config.title_mode = title_mode;
    config.hide_title_in_body = hide_title_in_body;
    config.show_line_numbers = show_line_numbers;
    config.show_link_arrows = show_link_arrows;
    config.default_view_mode = default_view_mode;
    config.new_notes_in_source_mode = config
        .new_note_editor_mode
        .map_or(new_notes_in_source_mode, |mode| {
            mode != NewNoteEditorMode::Rich
        });
    config.show_tray_icon = show_tray_icon;
    config.close_to_tray = close_to_tray;
    config.enable_wiki_links = enable_wiki_links;
    save_app_config(&config)?;
    Ok(())
}

// ── Quick Access ──

#[tauri::command]
pub async fn get_quick_access(
    state: State<'_, AppState>,
    vault_path: String,
) -> Result<Vec<NoteEntry>, String> {
    state.validate_vault(&vault_path)?;
    let read_guard = state.note_save.clone().lock_owned().await;
    tauri::async_runtime::spawn_blocking(move || {
        let _read_guard = read_guard;
        operations::get_quick_access_notes(&vault_path)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn add_quick_access(
    state: State<'_, AppState>,
    vault_path: String,
    note_relative: String,
) -> Result<(), String> {
    state.validate_vault(&vault_path)?;
    let _write_guard = state.note_save.lock().await;
    operations::add_quick_access(&vault_path, &note_relative)
}

#[tauri::command]
pub async fn remove_quick_access(
    state: State<'_, AppState>,
    vault_path: String,
    note_relative: String,
) -> Result<(), String> {
    state.validate_vault(&vault_path)?;
    let _write_guard = state.note_save.lock().await;
    operations::remove_quick_access(&vault_path, &note_relative)
}

#[tauri::command]
pub async fn reorder_quick_access(
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> Result<(), String> {
    let vault_path = state
        .config
        .lock()
        .map_err(|error| error.to_string())?
        .active_vault
        .clone()
        .ok_or("No active vault")?;
    let _write_guard = state.note_save.lock().await;
    operations::save_quick_access(&vault_path, &paths)
}

#[tauri::command]
pub async fn get_vault_stats(state: State<'_, AppState>) -> Result<VaultStats, String> {
    let vault_path = state
        .config
        .lock()
        .map_err(|error| error.to_string())?
        .active_vault
        .clone()
        .ok_or("No active vault")?;
    tauri::async_runtime::spawn_blocking(move || scan_vault_stats(&vault_path))
        .await
        .map_err(|error| error.to_string())?
}

fn scan_vault_stats(vault_path: &str) -> Result<VaultStats, String> {
    use rayon::prelude::*;
    let vault = Path::new(vault_path);

    let paths: Vec<PathBuf> = walkdir::WalkDir::new(vault)
        .into_iter()
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            let Ok(relative) = entry.path().strip_prefix(vault) else {
                return false;
            };
            let is_directory = entry.file_type().is_dir();
            if is_directory && entry.file_name() == ".trash" {
                return false;
            }
            // Prune metadata children except the attachments directory. Inspect
            // only vault-relative components, never names in the vault's parent.
            if relative
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|name| name == ".helixnotes")
            {
                return is_directory && entry.file_name() == "attachments";
            }
            true
        })
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .collect();

    // Stat files in parallel; each metadata() is a FUSE round-trip on Android.
    let (total_notes, total_attachments, notes_size, attachments_size) = paths
        .par_iter()
        .map(|path| {
            let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            if path.extension().and_then(|e| e.to_str()) == Some("md") {
                (1u64, 0u64, size, 0u64)
            } else {
                (0u64, 1u64, 0u64, size)
            }
        })
        .reduce(
            || (0u64, 0u64, 0u64, 0u64),
            |a, b| (a.0 + b.0, a.1 + b.1, a.2 + b.2, a.3 + b.3),
        );

    Ok(VaultStats {
        total_notes,
        total_attachments,
        notes_size,
        attachments_size,
        total_size: notes_size + attachments_size,
    })
}

#[cfg(test)]
mod vault_stats_tests {
    use super::scan_vault_stats;
    use std::path::Path;

    fn write_fixture(vault: &Path, files: &[(&[&str], &[u8])]) {
        for (components, contents) in files {
            let mut path = vault.to_path_buf();
            for component in *components {
                path.push(component);
            }
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
    }

    fn assert_stats(vault: &Path, expected: (u64, u64, u64, u64, u64)) {
        let stats = scan_vault_stats(vault.to_str().unwrap()).unwrap();
        assert_eq!(
            (
                stats.total_notes,
                stats.total_attachments,
                stats.notes_size,
                stats.attachments_size,
                stats.total_size,
            ),
            expected,
            "vault: {}",
            vault.display()
        );
    }

    #[test]
    fn vault_stats_preserve_file_classification_and_byte_totals() {
        let vault = tempfile::tempdir().unwrap();
        write_fixture(
            vault.path(),
            &[
                (&["Note.md"], b"note"),
                (&["Notebook", "Note.md"], "café".as_bytes()),
                (&["Empty.md"], b""),
                (&["Upper.MD"], b"upper"),
                (&["Notebook", "data.bin"], b"\0\x01\xff"),
                (&["README"], b"plain"),
            ],
        );

        assert_stats(vault.path(), (3, 3, 9, 13, 22));
    }

    #[test]
    fn vault_stats_include_only_attachment_subtrees_inside_metadata() {
        let vault = tempfile::tempdir().unwrap();
        write_fixture(
            vault.path(),
            &[
                (&[".helixnotes", "attachments", "image.png"], b"123"),
                (&[".helixnotes", "attachments", "Manual.md"], b"1234"),
                (
                    &[".helixnotes", "attachments", "Nested", "icon.svg"],
                    b"12345",
                ),
                (
                    &[".helixnotes", "attachments", ".trash-backup", "backup.bin"],
                    b"123456",
                ),
                (&[".helixnotes", "settings.json"], b"excluded"),
                (&[".helixnotes", "history", "Snapshot.md"], b"excluded"),
                (&[".helixnotes", "trash", "Deleted.md"], b"excluded"),
                (&[".helixnotes", "attachments-old", "old.png"], b"excluded"),
                (
                    &[".helixnotes", "attachments", ".trash", "deleted.png"],
                    b"excluded",
                ),
            ],
        );

        assert_stats(vault.path(), (1, 3, 4, 14, 18));
    }

    #[test]
    fn vault_stats_match_exact_directory_boundaries() {
        let vault = tempfile::tempdir().unwrap();
        write_fixture(
            vault.path(),
            &[
                (&[".trash-backup", "Note.md"], b"1"),
                (&[".helixnotes-backup", "Note.md"], b"12"),
                (&["attachments-old", "Note.md"], b"123"),
                (&["Work.notebook", "attachments-old", "Note.md"], b"1234"),
                (&["Work.notebook", ".trash-backup", "picture.png"], b"12345"),
                (&["Files", ".trash"], b"123456"),
                (&["Files", ".helixnotes"], b"1234567"),
                (
                    &["Work.notebook", ".helixnotes", "attachments", "photo.png"],
                    b"12345678",
                ),
                (&[".trash", "Deleted.md"], b"excluded"),
                (&["Work.notebook", ".trash", "deleted.png"], b"excluded"),
                (
                    &["Work.notebook", ".helixnotes", "history", "Snapshot.md"],
                    b"excluded",
                ),
                (
                    &["Work.notebook", ".helixnotes", "attachments-old", "old.png"],
                    b"excluded",
                ),
            ],
        );

        assert_stats(vault.path(), (4, 4, 10, 26, 36));
    }

    #[test]
    fn vault_stats_ignore_excluded_names_outside_the_vault() {
        let locations: &[&[&str]] = &[
            &[".trash", "vault"],
            &[".helixnotes", "history", "vault"],
            &[".helixnotes", "attachments-old", "vault"],
            &[".trash"],
            &[".helixnotes"],
        ];
        for components in locations {
            let root = tempfile::tempdir().unwrap();
            let mut vault = root.path().to_path_buf();
            for component in *components {
                vault.push(component);
            }
            write_fixture(
                &vault,
                &[
                    (&["Note.md"], b"hello"),
                    (&["Notebook", "photo.png"], b"123"),
                    (&[".helixnotes", "attachments", "photo.png"], b"12"),
                    (&[".helixnotes", "history", "Snapshot.md"], b"excluded"),
                    (&[".trash", "Deleted.md"], b"excluded"),
                ],
            );

            assert_stats(&vault, (1, 2, 5, 5, 10));
        }
    }
}

#[tauri::command]
pub fn import_obsidian(app: AppHandle) -> Result<(), String> {
    let vault_path = {
        let state = app.state::<AppState>();
        let config = state.config.lock().map_err(|e| e.to_string())?;
        config
            .active_vault
            .clone()
            .ok_or("No active vault".to_string())?
    };
    // Fire-and-forget: return immediately, do work in background thread
    std::thread::spawn(move || {
        use tauri::Emitter;
        match do_import_obsidian(app.clone(), &vault_path) {
            Ok(result) => {
                let _ = app.emit(
                    "import-done",
                    serde_json::json!({
                        "success": true,
                        "files_converted": result.files_converted,
                        "links_converted": result.links_converted,
                        "frontmatter_normalized": result.frontmatter_normalized,
                        "syntax_converted": result.syntax_converted,
                        "attachments_moved": result.attachments_moved,
                    }),
                );
            }
            Err(e) => {
                let _ = app.emit(
                    "import-done",
                    serde_json::json!({
                        "success": false,
                        "error": e,
                    }),
                );
            }
        }
    });
    Ok(())
}

fn do_import_obsidian(app: AppHandle, vault_path: &str) -> Result<ImportResult, String> {
    let state = app.state::<AppState>();
    let _maintenance_guard = state.vault_maintenance.blocking_lock();
    let _write_guard = state.note_save.blocking_lock();
    ensure_cleanup_idle(&state)?;
    state
        .importing
        .store(true, std::sync::atomic::Ordering::Relaxed);

    let result = crate::vault::import::import(vault_path);

    state
        .importing
        .store(false, std::sync::atomic::Ordering::Relaxed);

    result
}

// ── Orphaned attachment cleanup ──

#[derive(serde::Serialize)]
pub struct OrphanAttachment {
    pub name: String,
    pub size: u64,
}

// Conservatively find files in .helixnotes/attachments not referenced by ANY note. Scans every
// .md in the vault (including .helixnotes/trash, so a restorable trashed note keeps its files)
// plus notebook_icons.json and tag_styles.json. A single matcher finds all basename substrings
// in each source, first raw and then decoded in place (including URL-encoded paths).
// When in doubt a file is KEPT: a leftover orphan is harmless, a wrong deletion is not.
fn scan_orphaned_attachments(vault: &str) -> Result<Vec<(String, u64)>, String> {
    let attachments_dir = operations::helixnotes_dir(vault).join("attachments");
    let entries = match std::fs::read_dir(&attachments_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    let mut files: Vec<(String, u64)> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let p = entry.path();
        let metadata = p.metadata().map_err(|error| error.to_string())?;
        if metadata.is_file() {
            let name = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let size = metadata.len();
            files.push((name, size));
        }
    }
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let matcher = aho_corasick::AhoCorasick::new(files.iter().map(|(name, _)| name.as_str()))
        .map_err(|error| error.to_string())?;
    let mut referenced = vec![false; files.len()];
    let mut scan_source = |content: String| {
        // Overlapping matches retain shorter names contained in another attachment's name.
        for found in matcher.find_overlapping_iter(content.as_bytes()) {
            referenced[found.pattern().as_usize()] = true;
        }
        if !content.contains('%') {
            return;
        }
        let decoded = percent_decode(content);
        for found in matcher.find_overlapping_iter(&decoded) {
            referenced[found.pattern().as_usize()] = true;
        }
    };
    for entry in walkdir::WalkDir::new(vault) {
        let entry = entry.map_err(|error| error.to_string())?;
        let p = entry.path();
        if p.extension().and_then(|x| x.to_str()) == Some("md")
            && p.metadata().map_err(|error| error.to_string())?.is_file()
        {
            let content = std::fs::read_to_string(p).map_err(|error| error.to_string())?;
            scan_source(content);
        }
    }
    // Folder and tag icons live in attachments but are referenced here, not in notes. (#157)
    for mapping in ["notebook_icons.json", "tag_styles.json"] {
        let mapping_path = operations::helixnotes_dir(vault).join(mapping);
        match std::fs::read_to_string(&mapping_path) {
            Ok(content) => {
                let references = operations::attachment_metadata_references(mapping, &content)
                    .map_err(|error| format!("Invalid {mapping}: {error}"))?;
                scan_source(content);
                // JSON escapes (including Unicode) are references too. Retain
                // both the raw representation and decoded string values.
                for reference in references {
                    scan_source(reference);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    let orphans = files
        .into_iter()
        .enumerate()
        .filter_map(|(id, file)| (!referenced[id]).then_some(file))
        .collect();
    Ok(orphans)
}

#[tauri::command]
pub async fn find_orphaned_attachments(
    state: State<'_, AppState>,
    vault_path: String,
) -> Result<Vec<OrphanAttachment>, String> {
    state.validate_vault(&vault_path)?;
    let save_guard = state.note_save.clone().lock_owned().await;
    ensure_cleanup_idle(&state)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _save_guard = save_guard;
        let orphans = scan_orphaned_attachments(&vault_path)?;
        Ok(orphans
            .into_iter()
            .map(|(name, size)| OrphanAttachment { name, size })
            .collect())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn trash_orphaned_attachments(
    state: State<'_, AppState>,
    vault_path: String,
    names: Vec<String>,
) -> Result<u32, String> {
    state.validate_vault(&vault_path)?;
    let save_guard = state.note_save.clone().lock_owned().await;
    ensure_cleanup_idle(&state)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _save_guard = save_guard;
        trash_orphaned_files(&vault_path, &names)
    })
    .await
    .map_err(|error| error.to_string())?
}

fn ensure_cleanup_idle(state: &AppState) -> Result<(), String> {
    use std::sync::atomic::Ordering;
    if state.importing.load(Ordering::Acquire) || state.syncing.load(Ordering::Acquire) {
        Err("Attachment cleanup is unavailable while import or sync is running".to_string())
    } else {
        Ok(())
    }
}

fn trash_orphaned_files(vault: &str, names: &[String]) -> Result<u32, String> {
    // Re-scan now and only move files that are STILL orphaned (guards against a reference added
    // between scan and confirm), intersected with the caller's selection.
    let current: std::collections::HashSet<String> = scan_orphaned_attachments(vault)?
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    let attachments_dir = operations::helixnotes_dir(vault).join("attachments");
    let trash_dir = operations::helixnotes_dir(vault).join("trash");
    std::fs::create_dir_all(&trash_dir).map_err(|e| e.to_string())?;
    let stamp = chrono::Utc::now().format("%Y%m%d%H%M%S%3f").to_string();
    let mut moved = 0u32;
    for (i, name) in names.iter().enumerate() {
        if !current.contains(name) {
            continue;
        }
        // Path-traversal guard: only act on a bare filename inside the attachments dir.
        if std::path::Path::new(name)
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .as_deref()
            != Some(name.as_str())
        {
            continue;
        }
        let src = attachments_dir.join(name);
        match src.metadata() {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.to_string()),
        }
        let dest = trash_dir.join(format!("{}_{}_attachment_{}", stamp, i, name));
        std::fs::rename(&src, &dest).map_err(|error| error.to_string())?;
        moved += 1;
    }
    Ok(moved)
}

#[cfg(test)]
mod orphan_attachment_tests {
    use super::{scan_orphaned_attachments, trash_orphaned_files};
    use crate::vault::operations;

    #[test]
    fn invalid_icon_metadata_aborts_scan_and_removal_without_losing_attachments() {
        for (mapping, content) in [
            ("notebook_icons.json", "{"),
            ("notebook_icons.json", r#"{"Notebook":42}"#),
            ("tag_styles.json", r#"{"Work":"not a style"}"#),
            ("tag_styles.json", r#"{"Work":{"icon":false}}"#),
            ("tag_styles.json", r#"{"Work":{"color":"red"}}"#),
            ("tag_styles.json", r#"{"Work":{"unexpected":"keep.png"}}"#),
        ] {
            let root = tempfile::tempdir().unwrap();
            let vault = root.path().to_str().unwrap();
            operations::ensure_vault_structure(vault).unwrap();
            let storage = operations::helixnotes_dir(vault);
            let attachment = storage.join("attachments/keep.png");
            std::fs::write(&attachment, b"preserved").unwrap();
            std::fs::write(storage.join(mapping), content).unwrap();
            assert!(
                scan_orphaned_attachments(vault).is_err(),
                "{mapping}: {content}"
            );
            assert!(trash_orphaned_files(vault, &["keep.png".into()]).is_err());
            assert_eq!(std::fs::read(&attachment).unwrap(), b"preserved");
        }
    }

    #[test]
    fn json_escaped_unicode_icon_references_survive_cleanup() {
        let root = tempfile::tempdir().unwrap();
        let vault = root.path().to_str().unwrap();
        operations::ensure_vault_structure(vault).unwrap();
        let storage = operations::helixnotes_dir(vault);
        std::fs::write(storage.join("attachments/猫.png"), b"notebook").unwrap();
        std::fs::write(storage.join("attachments/é.png"), b"tag").unwrap();
        std::fs::write(
            storage.join("notebook_icons.json"),
            r#"{"Book":"attachments/\u732b.png"}"#,
        )
        .unwrap();
        std::fs::write(
            storage.join("tag_styles.json"),
            r#"{"Work":{"icon":"attachments/\u00e9.png"}}"#,
        )
        .unwrap();
        assert_eq!(
            trash_orphaned_files(vault, &["猫.png".into(), "é.png".into()]).unwrap(),
            0
        );
        assert_eq!(
            std::fs::read(storage.join("attachments/猫.png")).unwrap(),
            b"notebook"
        );
        assert_eq!(
            std::fs::read(storage.join("attachments/é.png")).unwrap(),
            b"tag"
        );
    }

    #[test]
    fn cleanup_keeps_plain_overlapping_and_literal_percent_basenames() {
        let root = tempfile::tempdir().unwrap();
        let vault = root.path().to_str().unwrap();
        operations::ensure_vault_structure(vault).unwrap();
        let attachments = operations::helixnotes_dir(vault).join("attachments");
        for name in [
            "plain.txt",
            "icon.png",
            "folder-icon.png",
            "folder-icon.png.backup",
            "literal%20space.png",
            "literal space.png",
            "orphan.png",
        ] {
            std::fs::write(attachments.join(name), b"image").unwrap();
        }
        std::fs::write(
            root.path().join("Mentions.md"),
            "Not links: prefixplain.txtsuffix folder-icon.png.backup literal%20space.png",
        )
        .unwrap();

        assert_eq!(
            scan_orphaned_attachments(vault).unwrap(),
            vec![("orphan.png".into(), 5)]
        );
    }

    #[test]
    fn cleanup_keeps_unicode_and_encoded_references_from_every_source() {
        let root = tempfile::tempdir().unwrap();
        let vault = root.path().to_str().unwrap();
        operations::ensure_vault_structure(vault).unwrap();
        let storage = operations::helixnotes_dir(vault);
        let attachments = storage.join("attachments");
        for name in [
            "raw 猫.png",
            "猫 spaced.png",
            "café.png",
            "%Q猫 image.png",
            "%G1broken image.png",
            "after-bad image.png",
            "trailing%",
            "trash ü.png",
            "history ね.png",
            "📁 icon.png",
            "é tag.png",
            "映像.png",
            "orphan.png",
        ] {
            std::fs::write(attachments.join(name), b"image").unwrap();
        }
        std::fs::write(
            root.path().join("Unicode.md"),
            "raw 猫.png 猫%20spaced.png %63%61%66%c3%a9.png\n\
             %Q猫%20image.png %G1broken%20image.png %FFafter-bad%20image.png trailing%",
        )
        .unwrap();
        std::fs::write(storage.join("trash/old.md"), "![trash](trash%20%C3%BC.png)").unwrap();
        std::fs::create_dir_all(storage.join("history/Old")).unwrap();
        std::fs::write(
            storage.join("history/Old/1.md"),
            "![history](history%20%E3%81%AD.png)",
        )
        .unwrap();
        std::fs::write(
            storage.join("notebook_icons.json"),
            r#"{"Notebook":"attachments/%F0%9F%93%81%20icon.png"}"#,
        )
        .unwrap();
        std::fs::write(
            storage.join("tag_styles.json"),
            r#"{"encoded":{"icon":"attachments/%C3%A9%20tag.png"},"raw":{"icon":"attachments/映像.png"}}"#,
        )
        .unwrap();

        assert_eq!(
            scan_orphaned_attachments(vault).unwrap(),
            vec![("orphan.png".into(), 5)]
        );
    }

    #[test]
    fn unreadable_mapping_aborts_even_after_all_attachments_are_referenced() {
        let root = tempfile::tempdir().unwrap();
        let vault = root.path().to_str().unwrap();
        operations::ensure_vault_structure(vault).unwrap();
        let storage = operations::helixnotes_dir(vault);
        let attachment = storage.join("attachments/keep.png");
        std::fs::write(&attachment, b"image").unwrap();
        std::fs::write(root.path().join("Note.md"), "keep.png").unwrap();
        std::fs::write(storage.join("notebook_icons.json"), [0xff]).unwrap();

        assert!(trash_orphaned_files(vault, &["keep.png".into()]).is_err());
        assert_eq!(std::fs::read(attachment).unwrap(), b"image");
    }

    #[test]
    fn cleanup_revalidates_references_and_only_trashes_selected_orphans() {
        let root = tempfile::tempdir().unwrap();
        let vault = root.path().to_str().unwrap();
        operations::ensure_vault_structure(vault).unwrap();
        let storage = operations::helixnotes_dir(vault);
        let attachments = storage.join("attachments");
        for name in [
            "late.png",
            "trashed image.png",
            "icon.png",
            "orphan.png",
            "unselected.png",
        ] {
            std::fs::write(attachments.join(name), b"image").unwrap();
        }
        std::fs::write(
            storage.join("trash/old.md"),
            "![kept](../attachments/trashed%20image.png)",
        )
        .unwrap();
        std::fs::write(
            storage.join("notebook_icons.json"),
            r#"{"Notebook":"attachments/icon.png"}"#,
        )
        .unwrap();
        let mut found: Vec<_> = scan_orphaned_attachments(vault)
            .unwrap()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        found.sort();
        assert_eq!(found, ["late.png", "orphan.png", "unselected.png"]);

        std::fs::write(root.path().join("New.md"), "![added](late.png)").unwrap();
        let selected = vec!["late.png".into(), "orphan.png".into(), "../New.md".into()];
        assert_eq!(trash_orphaned_files(vault, &selected).unwrap(), 1);
        for name in [
            "late.png",
            "trashed image.png",
            "icon.png",
            "unselected.png",
        ] {
            assert_eq!(std::fs::read(attachments.join(name)).unwrap(), b"image");
        }
        assert!(!attachments.join("orphan.png").exists());
        assert_eq!(
            std::fs::read_to_string(root.path().join("New.md")).unwrap(),
            "![added](late.png)"
        );
        let trashed = std::fs::read_dir(storage.join("trash"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .ends_with("_attachment_orphan.png")
            })
            .unwrap();
        assert_eq!(std::fs::read(trashed).unwrap(), b"image");
    }

    #[test]
    fn unreadable_reference_sources_abort_cleanup_without_moving_files() {
        let root = tempfile::tempdir().unwrap();
        let vault = root.path().to_str().unwrap();
        operations::ensure_vault_structure(vault).unwrap();
        let storage = operations::helixnotes_dir(vault);
        let attachment = storage.join("attachments/keep.png");
        std::fs::write(&attachment, b"image").unwrap();
        let note = root.path().join("Unreadable.md");
        std::fs::write(&note, [0xff, 0xfe]).unwrap();
        assert!(trash_orphaned_files(vault, &["keep.png".into()]).is_err());
        assert_eq!(std::fs::read(&attachment).unwrap(), b"image");

        std::fs::remove_file(note).unwrap();
        std::fs::create_dir(storage.join("tag_styles.json")).unwrap();
        assert!(trash_orphaned_files(vault, &["keep.png".into()]).is_err());
        assert_eq!(std::fs::read(attachment).unwrap(), b"image");
    }
}

fn percent_decode(s: String) -> Vec<u8> {
    // Reuse the source buffer and match bytes, so Unicode is neither re-encoded nor made lossy.
    // Invalid/truncated escapes remain literal; only a complete %HH consumes three bytes.
    let mut bytes = s.into_bytes();
    let mut read = 0;
    let mut write = 0;
    while read < bytes.len() {
        if bytes[read] == b'%' && read + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (
                (bytes[read + 1] as char).to_digit(16),
                (bytes[read + 2] as char).to_digit(16),
            ) {
                bytes[write] = ((hi << 4) | lo) as u8;
                read += 3;
                write += 1;
                continue;
            }
        }
        bytes[write] = bytes[read];
        read += 1;
        write += 1;
    }
    bytes.truncate(write);
    bytes
}

// ── Open files and URLs with the system default handler ──

fn active_vault_path<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    let state = app.state::<AppState>();
    let config = state.config.lock().map_err(|error| error.to_string())?;
    config
        .active_vault
        .as_deref()
        .map(PathBuf::from)
        .ok_or_else(|| "No active vault".to_string())
}

fn path_is_in_active_vault<R: Runtime>(app: &AppHandle<R>, path: &Path) -> bool {
    let Ok(vault) = active_vault_path(app)
        .and_then(|path| std::fs::canonicalize(path).map_err(|error| error.to_string()))
    else {
        return false;
    };
    let canonical = if path.exists() {
        std::fs::canonicalize(path).ok()
    } else {
        path.parent()
            .and_then(|parent| std::fs::canonicalize(parent).ok())
    };
    canonical.is_some_and(|path| path.starts_with(vault))
}

fn ensure_scoped_path<R: Runtime>(app: &AppHandle<R>, path: &Path) -> Result<(), String> {
    if app.fs_scope().is_allowed(path) {
        Ok(())
    } else {
        Err("Path was not selected by the user".to_string())
    }
}

fn ensure_readable_path<R: Runtime>(app: &AppHandle<R>, path: &Path) -> Result<(), String> {
    if path.is_file() && (path_is_in_active_vault(app, path) || app.fs_scope().is_allowed(path)) {
        Ok(())
    } else {
        Err("File must be inside the active vault or selected by the user".to_string())
    }
}

fn ensure_writable_path<R: Runtime>(app: &AppHandle<R>, path: &Path) -> Result<(), String> {
    if path_is_in_active_vault(app, path) || app.fs_scope().is_allowed(path) {
        Ok(())
    } else {
        Err("Destination must be inside the active vault or selected by the user".to_string())
    }
}

fn validate_external_url(url: &str) -> Result<(), String> {
    if url.chars().any(char::is_whitespace) {
        return Err("URL must not contain whitespace".to_string());
    }
    let parsed = reqwest::Url::parse(url).map_err(|_| "Invalid URL".to_string())?;
    match parsed.scheme() {
        "http" | "https" | "mailto" | "tel" | "sms" => Ok(()),
        _ => Err("Unsupported URL scheme".to_string()),
    }
}

#[cfg(target_os = "linux")]
fn open_linux(argument: &std::ffi::OsStr) -> Result<(), String> {
    let mut command = std::process::Command::new("xdg-open");
    command.arg(argument);
    if std::env::var("APPIMAGE").is_ok() {
        command
            .env_remove("LD_LIBRARY_PATH")
            .env_remove("LD_PRELOAD")
            .env_remove("GIO_LAUNCHED_DESKTOP_FILE")
            .env_remove("GIO_LAUNCHED_DESKTOP_FILE_PID");
        if let Ok(original_path) = std::env::var("PATH_ORIG") {
            command.env("PATH", original_path);
        }
    }
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Failed to open item: {error}"))
}

fn open_path_with_system(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    return open_linux(path.as_os_str());

    #[cfg(not(target_os = "linux"))]
    tauri_plugin_opener::open_path(path, None::<&str>).map_err(|error| error.to_string())
}

fn open_url_with_system(url: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    return open_linux(std::ffi::OsStr::new(url));

    #[cfg(not(target_os = "linux"))]
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(|error| error.to_string())
}

#[cfg(test)]
mod external_access_tests {
    use super::{
        ensure_readable_path, ensure_writable_path, read_note, save_note, validate_external_url,
    };
    use crate::state::AppState;
    use crate::types::AppConfig;
    use std::fs;
    use tauri::Manager;
    use tauri_plugin_fs::FsExt;

    #[test]
    fn external_urls_allow_supported_schemes() {
        for url in [
            "https://helixnotes.com",
            "http://example.com",
            "mailto:hello@example.com",
            "tel:+123456789",
            "sms:+123456789",
        ] {
            assert!(validate_external_url(url).is_ok(), "{url}");
        }
    }

    #[test]
    fn external_urls_reject_commands_and_unsupported_schemes() {
        for url in [
            "https://example.com & calc.exe",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "not a URL",
        ] {
            assert!(validate_external_url(url).is_err(), "{url}");
        }
    }

    #[tokio::test]
    async fn selected_external_markdown_can_be_viewed_but_not_saved_in_place() {
        let root = tempfile::tempdir().unwrap();
        let vault = root.path().join("vault");
        let vault_path = vault.to_string_lossy().into_owned();
        crate::vault::operations::ensure_vault_structure(&vault_path).unwrap();
        let outside = root.path().join("café 雪.md");
        let raw = "---\ntitle: External note\ncustom: preserved\n---\n# External note\n\n![Image](images/picture.png)\n";
        fs::write(&outside, raw).unwrap();
        let app = tauri::test::mock_builder()
            .plugin(tauri_plugin_fs::init())
            .manage(AppState::new(AppConfig {
                active_vault: Some(vault_path.clone()),
                ..Default::default()
            }))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let path = outside.to_string_lossy().into_owned();

        assert!(read_note(
            app.handle().clone(),
            app.state(),
            vault_path.clone(),
            path.clone()
        )
        .await
        .is_err());
        app.fs_scope().allow_file(&outside).unwrap();
        let note = read_note(
            app.handle().clone(),
            app.state(),
            vault_path.clone(),
            path.clone(),
        )
        .await
        .expect("an explicitly selected external Markdown file must open in the viewer");
        assert_eq!(note.path, path);
        assert_eq!(note.raw, raw);
        assert_eq!(note.meta.title, "External note");
        assert!(note.content.contains("![Image](images/picture.png)"));
        assert!(save_note(
            app.state(),
            vault_path,
            path,
            note.meta,
            "Changed".into(),
            note.raw
        )
        .await
        .is_err());
        assert_eq!(fs::read_to_string(&outside).unwrap(), raw);
    }

    #[tokio::test]
    async fn external_import_requires_scoped_attachments_and_keeps_its_queued_vault() {
        use futures::FutureExt;
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("A").to_string_lossy().into_owned();
        let b = root.path().join("B").to_string_lossy().into_owned();
        crate::vault::operations::ensure_vault_structure(&a).unwrap();
        crate::vault::operations::ensure_vault_structure(&b).unwrap();
        let external = root.path().join("external");
        fs::create_dir(&external).unwrap();
        let source = external.join("External.md");
        let image = external.join("photo.png");
        let raw = "![Image](photo.png)";
        fs::write(&source, raw).unwrap();
        fs::write(&image, b"image bytes").unwrap();
        let app = tauri::test::mock_builder()
            .plugin(tauri_plugin_fs::init())
            .manage(AppState::new(AppConfig {
                active_vault: Some(a.clone()),
                vaults: vec![
                    crate::types::VaultConfig {
                        path: a.clone(),
                        ..Default::default()
                    },
                    crate::types::VaultConfig {
                        path: b.clone(),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        app.fs_scope().allow_file(&source).unwrap();
        let plan = || {
            vec![crate::vault::operations::ExternalNoteReference {
                from: raw.find("photo.png").unwrap(),
                to: raw.find("photo.png").unwrap() + "photo.png".len(),
                href: "photo.png".into(),
                html: false,
                pdf: false,
            }]
        };
        let run = || {
            super::import_note(
                app.handle().clone(),
                app.state(),
                a.clone(),
                source.to_string_lossy().into_owned(),
                None,
                raw.into(),
                plan(),
            )
        };
        assert!(run().await.unwrap_err().contains("selected"));
        assert!(!std::path::Path::new(&a).join("External.md").exists());
        app.fs_scope().allow_file(&image).unwrap();
        let state = app.state::<AppState>();
        let writes = state.note_save.lock().await;
        let mut importing = Box::pin(run());
        assert!(importing.as_mut().now_or_never().is_none());
        state.config.lock().unwrap().active_vault = Some(b.clone());
        drop(writes);
        let note = importing.await.unwrap();
        assert!(std::path::Path::new(&note.path).starts_with(&a));
        assert!(!std::path::Path::new(&b).join("External.md").exists());
        assert_eq!(fs::read_to_string(source).unwrap(), raw);
        assert_eq!(fs::read(image).unwrap(), b"image bytes");
    }

    #[tokio::test]
    async fn imported_external_managed_attachments_use_the_source_vault_with_real_scopes() {
        use crate::{asset_scope, types::VaultConfig, vault::operations};
        let root = tempfile::tempdir().unwrap();
        let source_root = root.path().join("source");
        let destination = root
            .path()
            .join("destination")
            .to_string_lossy()
            .into_owned();
        operations::ensure_vault_structure(source_root.to_str().unwrap()).unwrap();
        operations::ensure_vault_structure(&destination).unwrap();
        std::fs::create_dir(source_root.join("Notebook")).unwrap();
        let source = source_root.join("Notebook/Note.md");
        let image = source_root.join(".helixnotes/attachments/photo%20).png");
        let href = ".helixnotes/attachments/photo%2520%29.png";
        let raw = format!("![Image]({href})");
        std::fs::write(&source, &raw).unwrap();
        std::fs::write(&image, b"source image").unwrap();
        let app = tauri::test::mock_builder()
            .plugin(tauri_plugin_fs::init())
            .manage(AppState::new(AppConfig {
                active_vault: Some(destination.clone()),
                vaults: vec![VaultConfig {
                    path: source_root.to_string_lossy().into_owned(),
                    ..Default::default()
                }],
                ..Default::default()
            }))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        app.fs_scope().allow_file(&source).unwrap();
        app.fs_scope()
            .allow_directory(source.parent().unwrap(), true)
            .unwrap();
        asset_scope::allow_external_note_assets(app.handle(), &source).unwrap();
        let from = raw.find(href).unwrap();
        let note = super::import_note(
            app.handle().clone(),
            app.state(),
            destination.clone(),
            source.to_string_lossy().into_owned(),
            None,
            raw.clone(),
            vec![operations::ExternalNoteReference {
                from,
                to: from + href.len(),
                href: href.into(),
                html: false,
                pdf: false,
            }],
        )
        .await
        .unwrap();
        assert!(note.raw.contains(".helixnotes/attachments/"));
        assert_eq!(std::fs::read_to_string(source).unwrap(), raw);
        assert_eq!(std::fs::read(image).unwrap(), b"source image");
        let files: Vec<_> =
            std::fs::read_dir(std::path::Path::new(&destination).join(".helixnotes/attachments"))
                .unwrap()
                .collect();
        assert_eq!(files.len(), 1);
        assert_eq!(
            std::fs::read(files[0].as_ref().unwrap().path()).unwrap(),
            b"source image"
        );
    }

    #[tokio::test]
    async fn external_note_scope_does_not_allow_other_files_or_internal_metadata() {
        let root = tempfile::tempdir().unwrap();
        let vault = root.path().join("vault");
        let vault_path = vault.to_string_lossy().into_owned();
        crate::vault::operations::ensure_vault_structure(&vault_path).unwrap();
        let outside = root.path().join("outside.md");
        let non_markdown = root.path().join("outside.txt");
        let internal = vault.join(".helixnotes/history/snapshot.md");
        fs::create_dir_all(internal.parent().unwrap()).unwrap();
        for path in [&outside, &non_markdown, &internal] {
            fs::write(path, "Original").unwrap();
        }
        let app = tauri::test::mock_builder()
            .plugin(tauri_plugin_fs::init())
            .manage(AppState::new(AppConfig {
                active_vault: Some(vault_path.clone()),
                ..Default::default()
            }))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let read = |path: &std::path::Path| {
            read_note(
                app.handle().clone(),
                app.state(),
                vault_path.clone(),
                path.to_string_lossy().into_owned(),
            )
        };
        assert!(read(&outside).await.is_err());
        for path in [&non_markdown, &internal] {
            app.fs_scope().allow_file(path).unwrap();
            assert!(read(path).await.is_err());
        }
        app.fs_scope().allow_file(&outside).unwrap();
        assert!(read_note(
            app.handle().clone(),
            app.state(),
            root.path().to_string_lossy().into_owned(),
            outside.to_string_lossy().into_owned()
        )
        .await
        .is_err());
        #[cfg(unix)]
        {
            let unselected = root.path().join("unselected.md");
            let link = vault.join("escape.md");
            fs::write(&unselected, "Private").unwrap();
            std::os::unix::fs::symlink(&unselected, &link).unwrap();
            assert!(read(&link).await.is_err());
        }
    }

    #[test]
    fn file_access_requires_the_active_vault_or_an_explicit_user_scope() {
        let root = std::env::temp_dir().join(format!(
            "helixnotes-external-access-{}",
            uuid::Uuid::new_v4()
        ));
        let vault = root.join("vault");
        let vault_file = vault.join("note.md");
        let outside_file = root.join("outside.txt");
        let outside_destination = root.join("export.txt");
        fs::create_dir_all(&vault).unwrap();
        fs::write(&vault_file, b"note").unwrap();
        fs::write(&outside_file, b"outside").unwrap();

        let config = AppConfig {
            active_vault: Some(vault.to_string_lossy().into_owned()),
            ..Default::default()
        };
        let app = tauri::test::mock_builder()
            .plugin(tauri_plugin_fs::init())
            .manage(AppState::new(config))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();

        assert!(ensure_readable_path(app.handle(), &vault_file).is_ok());
        assert!(ensure_readable_path(app.handle(), &outside_file).is_err());
        assert!(ensure_writable_path(app.handle(), &outside_destination).is_err());

        app.fs_scope().allow_file(&outside_file).unwrap();
        app.fs_scope().allow_file(&outside_destination).unwrap();
        assert!(ensure_readable_path(app.handle(), &outside_file).is_ok());
        assert!(ensure_writable_path(app.handle(), &outside_destination).is_ok());

        fs::remove_dir_all(root).unwrap();
    }
}

/// File types that are handed to the system's default application. Opening a file takes one click
/// on a link in a note, and notes and attachments arrive through sync, import and shared vaults.
/// Anything the system might run rather than display (scripts, executables, shortcuts, installers,
/// HTML, files without an extension) is shown in the file manager instead, under its real name.
const OPENABLE_EXTENSIONS: &[&str] = &[
    "txt", "md", "markdown", "log", "csv", "tsv", "json", "xml", "yaml", "yml", "toml", "pdf",
    "rtf", "doc", "docx", "odt", "xls", "xlsx", "ods", "ppt", "pptx", "odp", "epub", "png", "jpg",
    "jpeg", "gif", "webp", "bmp", "tif", "tiff", "heic", "heif", "avif", "ico", "mp3", "wav",
    "flac", "ogg", "oga", "opus", "m4a", "aac", "mp4", "m4v", "mkv", "mov", "webm", "avi", "zip",
    "7z", "tar", "gz", "tgz", "bz2", "xz", "rar", "ics", "vcf",
];

fn opens_with_default_application(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            OPENABLE_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
        })
}

#[tauri::command]
pub fn open_file(app: AppHandle, path: String) -> Result<(), String> {
    ensure_readable_path(&app, Path::new(&path))?;
    if opens_with_default_application(Path::new(&path)) {
        open_path_with_system(Path::new(&path))
    } else {
        tauri_plugin_opener::reveal_item_in_dir(path).map_err(|error| error.to_string())
    }
}

#[tauri::command]
pub fn reveal_file(app: AppHandle, path: String) -> Result<(), String> {
    ensure_readable_path(&app, Path::new(&path))?;
    tauri_plugin_opener::reveal_item_in_dir(path).map_err(|error| error.to_string())
}

#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    validate_external_url(&url)?;
    open_url_with_system(&url)
}

#[tauri::command]
pub fn copy_file_to(app: AppHandle, source: String, destination: String) -> Result<(), String> {
    ensure_readable_path(&app, Path::new(&source))?;
    ensure_writable_path(&app, Path::new(&destination))?;
    std::fs::copy(&source, &destination).map_err(|e| format!("Failed to copy file: {}", e))?;
    Ok(())
}

#[tauri::command]
pub fn write_bytes_to(app: AppHandle, destination: String, data: Vec<u8>) -> Result<(), String> {
    ensure_writable_path(&app, Path::new(&destination))?;
    std::fs::write(&destination, &data).map_err(|e| format!("Failed to write file: {}", e))?;
    Ok(())
}

// ── Backup ──

#[tauri::command]
pub fn create_backup(app: AppHandle, vault_path: String) -> Result<(), String> {
    let (backup_dir, include_attachments, max_count, bookmark_id) = {
        let state = app.state::<AppState>();
        state.validate_vault(&vault_path)?;
        let config = state.config.lock().map_err(|e| e.to_string())?;
        let bookmark_id = config
            .vaults
            .iter()
            .find(|vault| vault.path == vault_path)
            .and_then(|vault| vault.bookmark_id.clone());
        (
            crate::backup::get_backup_dir(&config.backup_location)?,
            config.backup_include_attachments,
            config.backup_max_count,
            bookmark_id,
        )
    };

    std::thread::spawn(move || {
        use tauri::Emitter;
        let state = app.state::<AppState>();
        let _maintenance = state.vault_maintenance.blocking_lock();
        let result = {
            let _writes = state.note_save.blocking_lock();
            crate::backup::create_backup(&vault_path, &backup_dir, include_attachments)
        };
        match result {
            Ok(entry) => {
                if let Ok(mut config) = state.config.lock() {
                    let mut next = config.clone();
                    if let Some(vault) = next.vaults.iter_mut().find(|candidate| {
                        vault_matches_identity(candidate, &vault_path, bookmark_id.as_deref())
                    }) {
                        vault.last_backup_time = Some(entry.created.clone());
                        match save_app_config(&next) {
                            Ok(()) => *config = next,
                            Err(error) => {
                                log::error!("Could not persist backup timestamp: {error}")
                            }
                        }
                    }
                }
                if let Err(error) =
                    crate::backup::cleanup_old_backups(&backup_dir, &vault_path, max_count)
                {
                    log::error!("Could not prune completed backups: {error}");
                }
                let _ = app.emit(
                    "backup-done",
                    serde_json::json!({
                        "vault_path": vault_path, "bookmark_id": bookmark_id,
                        "success": true, "entry": entry,
                    }),
                );
            }
            Err(error) => {
                let _ = app.emit(
                    "backup-done",
                    serde_json::json!({
                        "vault_path": vault_path, "bookmark_id": bookmark_id,
                        "success": false, "error": error,
                    }),
                );
            }
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn list_backups(
    state: State<'_, AppState>,
    vault_path: String,
) -> Result<Vec<BackupEntry>, String> {
    state.validate_vault(&vault_path)?;
    let backup_dir = {
        let config = state.config.lock().map_err(|e| e.to_string())?;
        crate::backup::get_backup_dir(&config.backup_location)?
    };
    tauri::async_runtime::spawn_blocking(move || {
        crate::backup::list_backups(&backup_dir, &vault_path)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub fn restore_backup(
    app: AppHandle,
    vault_path: String,
    backup_path: String,
) -> Result<(), String> {
    let backup_dir = {
        let state = app.state::<AppState>();
        state.validate_vault(&vault_path)?;
        let config = state.config.lock().map_err(|e| e.to_string())?;
        crate::backup::get_backup_dir(&config.backup_location)?
    };

    std::thread::spawn(move || {
        use std::sync::atomic::Ordering;
        use tauri::Emitter;
        let state = app.state::<AppState>();
        let _maintenance = state.vault_maintenance.blocking_lock();
        let result = {
            let _writes = state.note_save.blocking_lock();
            state.importing.store(true, Ordering::Release);
            let result = crate::backup::restore_backup(&vault_path, &backup_dir, &backup_path)
                // Still under the maintenance lock, so no sync can run in between.
                .and_then(|()| crate::sync::forget_baseline(&vault_path));
            state.importing.store(false, Ordering::Release);
            result
        };
        match result {
            Ok(()) => {
                if let Ok(Some(search)) = state.vault_snapshot(&vault_path) {
                    if let Err(error) = search.queue_vault_refresh(&vault_path) {
                        log::error!("Could not refresh restored vault search: {error}");
                    }
                }
                let _ = app.emit(
                    "file-changed",
                    FileEvent {
                        vault_path: vault_path.clone(),
                        event_type: "modify".into(),
                        path: vault_path.clone(),
                        note: None,
                    },
                );
                let _ = app.emit(
                    "vault-restored",
                    serde_json::json!({ "vault_path": vault_path }),
                );
                let _ = app.emit(
                    "restore-done",
                    serde_json::json!({
                        "vault_path": vault_path, "success": true,
                    }),
                );
            }
            Err(error) => {
                let _ = app.emit(
                    "restore-done",
                    serde_json::json!({
                        "vault_path": vault_path, "success": false, "error": error,
                    }),
                );
            }
        }
    });
    Ok(())
}

#[tauri::command]
pub fn delete_backup(
    state: State<'_, AppState>,
    vault_path: String,
    backup_path: String,
) -> Result<(), String> {
    state.validate_vault(&vault_path)?;
    let backup_dir = {
        let config = state.config.lock().map_err(|error| error.to_string())?;
        crate::backup::get_backup_dir(&config.backup_location)?
    };
    crate::backup::delete_backup(&backup_dir, &backup_path)
}

#[tauri::command]
pub fn set_backup_settings(
    state: State<'_, AppState>,
    enabled: bool,
    frequency: String,
    max_count: u32,
    location: Option<String>,
    include_attachments: bool,
) -> Result<(), String> {
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    config.backup_enabled = enabled;
    config.backup_frequency = frequency;
    config.backup_max_count = max_count;
    config.backup_location = location;
    config.backup_include_attachments = include_attachments;
    save_app_config(&config)?;
    Ok(())
}

// ── Version History ──

#[tauri::command]
pub async fn get_note_versions(
    state: State<'_, AppState>,
    vault_path: String,
    note_id: String,
) -> Result<Vec<crate::types::VersionEntry>, String> {
    state.validate_vault(&vault_path)?;
    let read_guard = state.note_save.clone().lock_owned().await;
    tauri::async_runtime::spawn_blocking(move || {
        let _read_guard = read_guard;
        crate::history::list_versions(&vault_path, &note_id)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn create_version(
    state: State<'_, AppState>,
    vault_path: String,
    path: String,
    note_id: String,
) -> Result<(), String> {
    state.validate_vault(&vault_path)?;
    let max_versions = state
        .config
        .lock()
        .map_err(|error| error.to_string())?
        .max_versions_per_note;
    let save_guard = state.note_save.clone().lock_owned().await;
    tauri::async_runtime::spawn_blocking(move || {
        let _save_guard = save_guard;
        let raw = operations::read_vault_note(&vault_path, &path)?.raw;
        crate::history::force_snapshot(&vault_path, &note_id, &raw, max_versions)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn get_note_version_content(
    state: State<'_, AppState>,
    vault_path: String,
    note_id: String,
    timestamp: String,
) -> Result<String, String> {
    state.validate_vault(&vault_path)?;
    let read_guard = state.note_save.clone().lock_owned().await;
    tauri::async_runtime::spawn_blocking(move || {
        let _read_guard = read_guard;
        crate::history::get_version(&vault_path, &note_id, &timestamp)
    })
    .await
    .map_err(|error| error.to_string())?
}

// ── AI ──

#[tauri::command]
pub async fn fetch_ai_models(
    provider: String,
    api_key: String,
) -> Result<Vec<crate::ai::models::AiModel>, String> {
    crate::ai::models::fetch_models(&provider, &api_key).await
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AiImageContext {
    vault_path: String,
    note_path: String,
    paths: Vec<String>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AiRequestConfig {
    provider: Option<String>,
    model: String,
    base_url: Option<String>,
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn set_ai_settings(
    state: State<'_, AppState>,
    provider: Option<String>,
    api_key: Option<String>,
    model: String,
    writing_style: Option<String>,
    base_url: Option<String>,
    ollama_api_key: Option<String>,
    openai_compatible_base_url: Option<String>,
    openai_compatible_api_key: Option<String>,
) -> Result<(), String> {
    let mut current = state.config.lock().map_err(|e| e.to_string())?;
    let mut config = current.clone();
    let key = api_key
        .map(|key| key.trim().to_string())
        .filter(|key| !key.is_empty());
    let model = model.trim().to_string();
    if model.len() > 512
        || key.as_ref().is_some_and(|key| key.len() > 8192)
        || writing_style
            .as_ref()
            .is_some_and(|style| style.len() > 256 * 1024)
    {
        return Err("AI settings exceed the size limit".into());
    }
    match provider.as_deref() {
        Some("openai") => config.openai_api_key = key,
        Some("ollama") => {
            config.ollama_base_url = base_url.filter(|u| !u.trim().is_empty());
            config.ollama_api_key = ollama_api_key.filter(|k| !k.is_empty());
        }
        Some("openai_compatible") => {
            config.openai_compatible_base_url =
                openai_compatible_base_url.filter(|u| !u.trim().is_empty());
            config.openai_compatible_api_key = openai_compatible_api_key.filter(|k| !k.is_empty());
        }
        Some("anthropic") => config.ai_api_key = key,
        None => {} // Turning AI off must not erase saved credentials.
        _ => return Err("Unsupported AI provider".into()),
    }
    let remembered = (!model.is_empty()).then(|| model.clone());
    match provider.as_deref() {
        Some("openai") => config.openai_model = remembered,
        Some("anthropic") => config.anthropic_model = remembered,
        Some("ollama") => config.ollama_model = remembered,
        Some("openai_compatible") => config.openai_compatible_model = remembered,
        _ => {}
    }
    config.ai_provider = provider;
    config.ai_model = model;
    config.ai_writing_style = writing_style.filter(|s| !s.trim().is_empty());
    save_app_config(&config)?;
    *current = config;
    Ok(())
}

#[tauri::command]
pub fn test_ai_connection(app: AppHandle) -> Result<(), String> {
    let (provider, api_key, model, base_url) = {
        let state = app.state::<AppState>();
        let config = state.config.lock().map_err(|e| e.to_string())?;
        let provider = config
            .ai_provider
            .clone()
            .ok_or("AI is disabled. Choose a provider in Settings.")?;
        let key = match provider.as_str() {
            "ollama" => Some(config.ollama_api_key.clone().unwrap_or_default()),
            "openai_compatible" => {
                Some(config.openai_compatible_api_key.clone().unwrap_or_default())
            }
            "openai" => config.openai_api_key.clone(),
            _ => config.ai_api_key.clone(),
        }
        .ok_or("No API key configured")?;
        let model = config.ai_model.clone();
        let base_url = match provider.as_str() {
            "openai_compatible" => config.openai_compatible_base_url.clone(),
            _ => config.ollama_base_url.clone(),
        };
        (provider, key, model, base_url)
    };
    if model.trim().is_empty()
        || !matches!(
            provider.as_str(),
            "openai" | "anthropic" | "ollama" | "openai_compatible"
        )
    {
        return Err("Choose an AI provider and model in Settings".into());
    }

    std::thread::spawn(move || {
        use tauri::Emitter;
        let rt = tokio::runtime::Runtime::new().unwrap();
        let result = rt.block_on(crate::ai::test_connection(
            &provider,
            &api_key,
            &model,
            base_url.as_deref(),
        ));
        match result {
            Ok(msg) => {
                let _ = app.emit(
                    "ai-test-result",
                    serde_json::json!({ "success": true, "message": msg }),
                );
            }
            Err(e) => {
                let _ = app.emit(
                    "ai-test-result",
                    serde_json::json!({ "success": false, "error": e }),
                );
            }
        }
    });
    Ok(())
}

// ── Sync (WebDAV) ──

fn vault_matches_identity(vault: &VaultConfig, path: &str, bookmark_id: Option<&str>) -> bool {
    if let Some(bookmark_id) = bookmark_id {
        vault.bookmark_id.as_deref() == Some(bookmark_id)
    } else {
        vault.bookmark_id.is_none() && vault.path == path
    }
}

fn active_vault_index(config: &AppConfig) -> Result<usize, String> {
    let active = config.active_vault.as_deref().ok_or("No active vault")?;
    config
        .vaults
        .iter()
        .position(|vault| {
            vault_matches_identity(vault, active, config.active_bookmark_id.as_deref())
        })
        .ok_or_else(|| "Active vault not found in config".to_string())
}

fn active_vault_config(config: &AppConfig) -> Result<&VaultConfig, String> {
    Ok(&config.vaults[active_vault_index(config)?])
}

#[cfg(test)]
mod vault_identity_tests {
    use super::*;

    #[test]
    fn bookmark_identity_disambiguates_vaults_with_the_same_path() {
        let mut config = AppConfig {
            active_vault: Some("/same/path".to_string()),
            vaults: vec![
                VaultConfig {
                    path: "/same/path".to_string(),
                    name: "Local".to_string(),
                    ..Default::default()
                },
                VaultConfig {
                    path: "/same/path".to_string(),
                    name: "Files".to_string(),
                    bookmark_id: Some("bookmark".to_string()),
                    ..Default::default()
                },
            ],
            active_bookmark_id: Some("bookmark".to_string()),
            ..Default::default()
        };
        assert_eq!(active_vault_config(&config).unwrap().name, "Files");

        config.active_bookmark_id = None;
        assert_eq!(active_vault_config(&config).unwrap().name, "Local");
    }

    #[test]
    fn the_folder_request_setting_reaches_the_sync_and_older_configs_get_the_default() {
        let mut config = AppConfig {
            active_vault: Some("/v".to_string()),
            vaults: vec![VaultConfig {
                path: "/v".to_string(),
                name: "v".to_string(),
                sync_provider: Some("webdav".to_string()),
                webdav_url: Some("https://x.test/dav".to_string()),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(sync_config_from(&config).unwrap().listing_parallelism, 0);
        config.vaults[0].sync_folder_requests = 3;
        assert_eq!(sync_config_from(&config).unwrap().listing_parallelism, 3);

        // A vault saved before the setting existed has no such field.
        let older: VaultConfig = serde_json::from_str(r#"{"path":"/v","name":"v"}"#).unwrap();
        assert_eq!(older.sync_folder_requests, 0);
    }
}

fn sync_config_from(config: &AppConfig) -> Result<crate::sync::WebdavConfig, String> {
    let v = active_vault_config(config)?;
    if v.sync_provider.as_deref() != Some("webdav") {
        return Err("Sync is not configured".to_string());
    }
    let url = v
        .webdav_url
        .clone()
        .filter(|u| !u.trim().is_empty())
        .ok_or("WebDAV URL is not set")?;
    Ok(crate::sync::WebdavConfig {
        url,
        username: v.webdav_username.clone().unwrap_or_default(),
        password: v.webdav_password.clone().unwrap_or_default(),
        listing_parallelism: v.sync_folder_requests as usize,
    })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn set_sync_settings(
    state: State<'_, AppState>,
    provider: Option<String>,
    url: Option<String>,
    username: Option<String>,
    password: Option<String>,
    sync_on_open: bool,
    sync_on_change: bool,
    sync_interval_minutes: u32,
    sync_folder_requests: u32,
) -> Result<(), String> {
    let mut config = state.config.lock().map_err(|e| e.to_string())?;
    let active_index = active_vault_index(&config)?;
    let v = &mut config.vaults[active_index];
    v.sync_provider = provider.filter(|p| !p.is_empty());
    v.webdav_url = url.filter(|u| !u.trim().is_empty());
    v.webdav_username = username.filter(|u| !u.is_empty());
    v.webdav_password = password.filter(|p| !p.is_empty());
    v.sync_on_open = sync_on_open;
    v.sync_on_change = sync_on_change;
    v.sync_interval_minutes = sync_interval_minutes;
    v.sync_folder_requests =
        crate::sync::effective_listing_parallelism(sync_folder_requests as usize) as u32;
    save_app_config(&config)?;
    Ok(())
}

#[tauri::command]
pub fn test_sync_connection(app: AppHandle) -> Result<(), String> {
    let cfg = {
        let state = app.state::<AppState>();
        let config = state.config.lock().map_err(|e| e.to_string())?;
        sync_config_from(&config)?
    };
    std::thread::spawn(move || {
        use tauri::Emitter;
        match crate::sync::test_connection(cfg) {
            Ok(msg) => {
                let _ = app.emit(
                    "sync-test-result",
                    serde_json::json!({ "success": true, "message": msg }),
                );
            }
            Err(e) => {
                let _ = app.emit(
                    "sync-test-result",
                    serde_json::json!({ "success": false, "error": e }),
                );
            }
        }
    });
    Ok(())
}

#[tauri::command]
pub fn sync_now(app: AppHandle) -> Result<(), String> {
    use std::sync::atomic::Ordering;
    // Guard against overlapping syncs (manual button + interval + on-change can collide).
    if app.state::<AppState>().syncing.swap(true, Ordering::SeqCst) {
        return Ok(()); // a sync is already running
    }
    let (vault, bookmark_id, cfg) = {
        let state = app.state::<AppState>();
        let config = match state.config.lock() {
            Ok(c) => c,
            Err(e) => {
                state.syncing.store(false, Ordering::SeqCst);
                return Err(e.to_string());
            }
        };
        let gathered = config
            .active_vault
            .clone()
            .ok_or_else(|| "No active vault".to_string())
            .and_then(|vault| {
                sync_config_from(&config).map(|cfg| (vault, config.active_bookmark_id.clone(), cfg))
            });
        match gathered {
            Ok(vault_config) => vault_config,
            Err(e) => {
                drop(config);
                state.syncing.store(false, Ordering::SeqCst);
                return Err(e);
            }
        }
    };
    std::thread::spawn(move || {
        use tauri::Emitter;
        let result = crate::sync::run_sync(app.clone(), vault.clone(), bookmark_id.clone(), cfg);
        app.state::<AppState>()
            .syncing
            .store(false, Ordering::SeqCst);
        match result {
            Ok(summary) => {
                let ts = chrono::Utc::now().to_rfc3339();
                if let Ok(mut config) = app.state::<AppState>().config.lock() {
                    if let Some(vault_config) = config.vaults.iter_mut().find(|candidate| {
                        vault_matches_identity(candidate, &vault, bookmark_id.as_deref())
                    }) {
                        vault_config.last_sync_time = Some(ts.clone());
                    }
                    let _ = save_app_config(&config);
                }
                let _ = app.emit(
                    "sync-done",
                    serde_json::json!({ "vault_path": vault, "bookmark_id": bookmark_id, "success": true, "summary": summary, "last_sync_time": ts }),
                );
            }
            Err(e) => {
                let _ = app.emit(
                    "sync-error",
                    serde_json::json!({ "vault_path": vault, "bookmark_id": bookmark_id, "success": false, "error": e }),
                );
            }
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn ai_ask(
    app: AppHandle,
    action: String,
    text: String,
    custom_prompt: Option<String>,
    request_id: String,
    image_context: Option<AiImageContext>,
    expected_config: Option<AiRequestConfig>,
) -> Result<(), String> {
    if text.len() + custom_prompt.as_ref().map_or(0, String::len) > 2 * 1024 * 1024 {
        return Err("AI text exceeds the 2 MiB request limit".into());
    }
    let (provider, api_key, model, writing_style, base_url) = {
        let state = app.state::<AppState>();
        let config = state.config.lock().map_err(|e| e.to_string())?;
        let provider = config
            .ai_provider
            .clone()
            .ok_or("AI is disabled. Choose a provider in Settings.")?;
        let key = match provider.as_str() {
            "ollama" => Some(config.ollama_api_key.clone().unwrap_or_default()),
            "openai_compatible" => {
                Some(config.openai_compatible_api_key.clone().unwrap_or_default())
            }
            "openai" => config.openai_api_key.clone(),
            _ => config.ai_api_key.clone(),
        }
        .ok_or("No API key configured. Go to Settings > AI to set up your API key.")?;
        let model = config.ai_model.clone();
        let style = config.ai_writing_style.clone();
        let base_url = match provider.as_str() {
            "openai_compatible" => config.openai_compatible_base_url.clone(),
            _ => config.ollama_base_url.clone(),
        };
        (provider, key, model, style, base_url)
    };

    if let Some(expected) = expected_config {
        let relevant_base = matches!(provider.as_str(), "ollama" | "openai_compatible");
        if expected.provider.as_deref() != Some(provider.as_str())
            || expected.model != model
            || (relevant_base && expected.base_url != base_url)
        {
            return Err(
                "AI settings changed. Reopen AI actions before sending this request.".into(),
            );
        }
    } else if image_context.is_some() {
        return Err("Confirm the AI destination before including images".into());
    }
    if model.trim().is_empty() {
        return Err("Choose an AI model in Settings before starting".into());
    }
    if !matches!(
        provider.as_str(),
        "openai" | "anthropic" | "ollama" | "openai_compatible"
    ) {
        return Err("Unsupported AI provider".into());
    }
    let images = if let Some(context) = image_context {
        let state = app.state::<AppState>();
        state.validate_vault(&context.vault_path)?;
        let guard = state.note_save.clone().lock_owned().await;
        tauri::async_runtime::spawn_blocking(move || {
            let _guard = guard;
            crate::ai::images::prepare(&context.vault_path, &context.note_path, &context.paths)
        })
        .await
        .map_err(|_| "AI image preparation failed")??
    } else {
        Vec::new()
    };

    if writing_style
        .as_ref()
        .is_some_and(|style| style.len() > 256 * 1024)
        || model.len() > 512
    {
        return Err("AI settings exceed the size limit".into());
    }
    let mut system_prompt = "You are a helpful writing assistant inside a note-taking app called HelixNotes. \
        You help users improve, rewrite, summarize, and transform their text. \
        Return ONLY the resulting text - no explanations, no markdown code fences, no preamble. \
        Preserve the original language of the text unless specifically asked to translate. \
        Preserve any markdown formatting (bold, italic, links, images, tables, etc.) unless the user asks to change it. \
        If the text contains placeholders like __MEDIA_0__, __MEDIA_1__, etc., keep them exactly as they are in their original positions - they represent images and embedded files.".to_string();

    if let Some(ref style) = writing_style {
        system_prompt.push_str(&format!(
            "\n\nThe user's preferred writing style: {}",
            style
        ));
    }

    if action == "describe_images" && images.is_empty() {
        return Err("Select images before requesting a description".into());
    }
    let user_message = match action.as_str() {
        "describe_images" => format!("Describe the attached images, including readable text and relevant details. Preserve the existing text and every media placeholder; add descriptions alongside them:\n\n{}", text),
        "improve" => format!("Improve the writing quality of this text while keeping the same meaning and tone:\n\n{}", text),
        "fix_grammar" => format!("Fix all grammar, spelling, and punctuation errors in this text. Keep the original style:\n\n{}", text),
        "shorter" => format!("Make this text more concise while keeping the key points:\n\n{}", text),
        "longer" => format!("Expand this text with more detail while keeping the same style and tone:\n\n{}", text),
        "professional" => format!("Rewrite this text in a professional, formal tone:\n\n{}", text),
        "friendly" => format!("Rewrite this text in a casual, friendly tone:\n\n{}", text),
        "summarize" => format!("Write a brief summary of this text:\n\n{}", text),
        "explain" => format!("Explain this text in simpler terms:\n\n{}", text),
        "translate_en" => format!("Translate this text to English:\n\n{}", text),
        "translate_nl" => format!("Translate this text to Dutch:\n\n{}", text),
        "translate_de" => format!("Translate this text to German:\n\n{}", text),
        "translate_fr" => format!("Translate this text to French:\n\n{}", text),
        "translate_es" => format!("Translate this text to Spanish:\n\n{}", text),
        "custom" => {
            let prompt = custom_prompt.unwrap_or_else(|| "Improve this text".to_string());
            format!("{}\n\n{}", prompt, text)
        }
        _ => format!("Improve this text:\n\n{}", text),
    };

    crate::ai::ai_request(
        app,
        provider,
        api_key,
        model,
        system_prompt,
        user_message,
        request_id,
        base_url,
        images,
    );
    Ok(())
}

// ── Helpers ──

// On mobile (Android + iOS) the OS config dir is injected at startup via the Tauri
// path resolver, since dirs::config_dir() is not reliable in the app sandbox.
static MOBILE_CONFIG_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

#[cfg(mobile)]
pub fn set_mobile_config_dir(path: std::path::PathBuf) {
    let _ = MOBILE_CONFIG_DIR.set(path);
}

pub(crate) fn app_config_path() -> Result<std::path::PathBuf, String> {
    // Prefer the injected mobile dir when present (set only on mobile); fall back to
    // the platform config dir on desktop.
    let app_dir = if let Some(mobile_dir) = MOBILE_CONFIG_DIR.get() {
        mobile_dir.join("helixnotes")
    } else if let Some(config_dir) = dirs::config_dir() {
        config_dir.join("helixnotes")
    } else {
        return Err("Config directory not available yet".to_string());
    };
    std::fs::create_dir_all(&app_dir).map_err(|e| e.to_string())?;
    Ok(app_dir.join("config.json"))
}

pub fn load_app_config() -> AppConfig {
    let mut config: AppConfig = app_config_path()
        .ok()
        .map(|path| read_app_config(&path))
        .unwrap_or_default();
    let migrated_sync = migrate_global_sync_to_vault(&mut config);
    let migrated_font = adopt_font_size_as_preference(&mut config);
    if migrated_sync || migrated_font {
        let _ = save_app_config(&config);
    }
    config
}

/// Reads the configuration, falling back to the defaults when there is none. A file that exists but
/// cannot be parsed is first copied aside: the defaults are saved over it on the next change, and
/// it holds the vault list, sync credentials, API keys and custom themes.
fn read_app_config(path: &Path) -> AppConfig {
    let Ok(text) = std::fs::read_to_string(path) else {
        return AppConfig::default();
    };
    match serde_json::from_str(&text) {
        Ok(config) => config,
        Err(error) => {
            if !text.trim().is_empty() {
                keep_unreadable_config(path, &text, &error.to_string());
            }
            AppConfig::default()
        }
    }
}

fn keep_unreadable_config(path: &Path, text: &str, reason: &str) {
    let Some(folder) = path.parent() else { return };
    // One copy per distinct content: loading again before anything is saved must not pile them up.
    let already_kept = std::fs::read_dir(folder).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("config.unreadable-")
                && std::fs::read_to_string(entry.path()).is_ok_and(|kept| kept == text)
        })
    });
    if already_kept {
        return;
    }
    let copy = folder.join(format!(
        "config.unreadable-{}.json",
        chrono::Utc::now().format("%Y%m%d-%H%M%S")
    ));
    match write_private_file(&copy, text.as_bytes()) {
        Ok(()) => eprintln!(
            "Configuration could not be read ({reason}); a copy was kept at {}",
            copy.display()
        ),
        Err(error) => eprintln!(
            "Configuration could not be read ({reason}), and no copy could be kept: {error}"
        ),
    }
}

// One-time migration: the size in use when the preference was introduced becomes the preference,
// so resetting the zoom does not fall back to the built-in default for existing users.
fn adopt_font_size_as_preference(config: &mut AppConfig) -> bool {
    if config.preferred_font_size.is_some() || config.font_size.is_none() {
        return false;
    }
    config.preferred_font_size = config.font_size;
    true
}

// One-time migration: WebDAV sync moved from global AppConfig to per-vault VaultConfig.
// The old global settings go to the active vault if it has none yet, and are then cleared. Left in
// place, they were copied again at every start into whichever vault was active and had sync
// disabled, undoing "Disabled" and pointing a second vault at the first one's remote folder.
fn migrate_global_sync_to_vault(config: &mut AppConfig) -> bool {
    if config.sync_provider.is_none() && config.webdav_url.is_none() {
        return false;
    }
    let Ok(active_index) = active_vault_index(config) else {
        return false;
    };
    let g_provider = config.sync_provider.take();
    let g_url = config.webdav_url.take();
    let g_user = config.webdav_username.take();
    let g_pass = config.webdav_password.take();
    let g_on_open = std::mem::take(&mut config.sync_on_open);
    let g_on_change = std::mem::take(&mut config.sync_on_change);
    let g_interval = std::mem::take(&mut config.sync_interval_minutes);
    let g_last = config.last_sync_time.take();
    let v = &mut config.vaults[active_index];
    if v.sync_provider.is_none() && v.webdav_url.is_none() {
        v.sync_provider = g_provider;
        v.webdav_url = g_url;
        v.webdav_username = g_user;
        v.webdav_password = g_pass;
        v.sync_on_open = g_on_open;
        v.sync_on_change = g_on_change;
        v.sync_interval_minutes = g_interval;
        v.last_sync_time = g_last;
    }
    true
}

/// Writes an owner-only file by replacing it in one step: the data goes to a temporary file in the
/// same folder, is flushed to disk and then renamed over the target. A crash or a full disk during
/// the write leaves the previous file intact instead of an empty or half-written one.
fn write_private_file(path: &std::path::Path, data: &[u8]) -> Result<(), String> {
    use std::io::Write;

    let folder = path.parent().ok_or("File has no parent directory")?;
    let mut temporary = tempfile::Builder::new()
        .prefix(".helixnotes-config-")
        .tempfile_in(folder)
        .map_err(|error| error.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temporary
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|error| error.to_string())?;
    }
    temporary
        .write_all(data)
        .map_err(|error| error.to_string())?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    temporary
        .persist(path)
        .map(|_| ())
        .map_err(|error| error.error.to_string())
}

#[cfg(all(test, unix))]
mod config_permission_tests {
    use super::write_private_file;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn config_files_are_owner_only() {
        let path = std::env::temp_dir().join(format!(
            "helixnotes-config-permissions-{}.json",
            uuid::Uuid::new_v4()
        ));
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

        write_private_file(&path, b"secret").unwrap();

        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"secret");
        std::fs::remove_file(path).unwrap();
    }
}

fn save_app_config(config: &AppConfig) -> Result<(), String> {
    let path = app_config_path()?;
    save_app_config_to(config, &path)
}

pub(crate) fn save_app_config_to(config: &AppConfig, path: &Path) -> Result<(), String> {
    let data = serde_json::to_string_pretty(config).map_err(|e| e.to_string())?;
    write_private_file(path, data.as_bytes())?;
    Ok(())
}

// ── Install Type Detection ──

#[tauri::command]
pub fn is_mobile_platform() -> bool {
    // Compile-time platform: true only for the Android/iOS builds. Authoritative, unlike the
    // webview user-agent, which some desktop WebKitGTK builds report mobile-looking (issue #63).
    cfg!(mobile)
}

#[tauri::command]
pub fn get_install_type() -> String {
    // Build-time override for distro packagers (e.g. Solus): build with
    // HELIXNOTES_INSTALL_TYPE=solus to report that type and suppress the in-app updater.
    if let Some(forced) = option_env!("HELIXNOTES_INSTALL_TYPE") {
        if !forced.is_empty() {
            return forced.to_string();
        }
    }

    // On mobile (iOS/Android) the concept of install type is irrelevant and the
    // Linux detection below would attempt std::process::Command which is forbidden
    // in the iOS sandbox. Return early.
    if cfg!(mobile) {
        return "mobile".to_string();
    }

    if cfg!(target_os = "macos") {
        "macos".to_string()
    } else if cfg!(target_os = "windows") {
        "windows".to_string()
    } else if std::path::Path::new("/var/lib/dpkg/info/helix-notes.list").exists() {
        "deb".to_string()
    } else if std::path::Path::new("/var/lib/pacman/local").exists()
        && ["helixnotes", "helixnotes-bin", "helixnotes-appimage-bin"]
            .iter()
            .any(|pkg| {
                std::process::Command::new("pacman")
                    .args(["-Q", pkg])
                    .output()
                    .map(|o| o.status.success())
                    .unwrap_or(false)
            })
    {
        "aur".to_string()
    } else if std::env::var("APPIMAGE").is_ok() {
        "appimage".to_string()
    } else {
        "native".to_string()
    }
}

#[cfg(test)]
mod config_resilience_tests {
    use super::*;

    fn config_from(json: &str) -> (tempfile::TempDir, AppConfig) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("config.json");
        std::fs::write(&path, json).unwrap();
        let config = read_app_config(&path);
        (folder, config)
    }

    fn kept_copies(folder: &Path) -> Vec<String> {
        std::fs::read_dir(folder)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name.starts_with("config.unreadable-"))
            .collect()
    }

    #[test]
    fn missing_keys_and_damaged_entries_do_not_blank_the_configuration() {
        // No `theme`, a custom theme without its colors, a vault without a path, a toolbar of the wrong shape.
        let (folder, config) = config_from(
            r##"{"vaults":[{"path":"/notes","name":"Notes","webdav_url":"https://dav.example/x"},{"name":"broken"}],
                "active_vault":"/notes","font_size":18,"toolbar_layout":"oops",
                "custom_themes":[{"id":"a","name":"A","is_dark":true},
                  {"id":"b","name":"B","is_dark":false,"colors":{"bg_primary":"#fff","bg_secondary":"#fff","bg_tertiary":"#fff","bg_hover":"#fff","bg_active":"#fff","bg_editor":"#fff","text_primary":"#000","text_secondary":"#000","border_color":"#000"}}]}"##,
        );
        assert_eq!(config.vaults.len(), 1);
        assert_eq!(
            config.vaults[0].webdav_url.as_deref(),
            Some("https://dav.example/x")
        );
        assert_eq!(config.active_vault.as_deref(), Some("/notes"));
        assert_eq!(config.font_size, Some(18));
        assert_eq!(config.theme, AppConfig::default().theme);
        assert!(config.toolbar_layout.is_none());
        assert_eq!(config.custom_themes.len(), 1);
        assert_eq!(config.custom_themes[0].id, "b");
        assert!(kept_copies(folder.path()).is_empty());
    }

    #[test]
    fn an_unreadable_configuration_is_kept_aside_once() {
        let (folder, config) =
            config_from(r#"{"vaults":[{"path":"/notes","name":"Notes"}],"active_va"#);
        assert!(config.vaults.is_empty());
        let copies = kept_copies(folder.path());
        assert_eq!(copies.len(), 1);
        assert_eq!(
            std::fs::read_to_string(folder.path().join(&copies[0])).unwrap(),
            r#"{"vaults":[{"path":"/notes","name":"Notes"}],"active_va"#
        );
        // Loading again before anything is saved keeps no second copy.
        read_app_config(&folder.path().join("config.json"));
        assert_eq!(kept_copies(folder.path()).len(), 1);
        // No file and an empty file are a fresh start, not damage.
        assert!(read_app_config(&folder.path().join("absent.json"))
            .vaults
            .is_empty());
        let (empty, _) = config_from("");
        assert!(kept_copies(empty.path()).is_empty());
    }

    #[test]
    fn saving_replaces_the_file_in_one_step_and_leaves_nothing_behind() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("config.json");
        std::fs::write(&path, "previous").unwrap();
        save_app_config_to(&AppConfig::default(), &path).unwrap();
        assert!(read_app_config(&path).vaults.is_empty());
        let names: Vec<_> = std::fs::read_dir(folder.path())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("config.json")]);
    }

    fn vault(path: &str) -> crate::types::VaultConfig {
        serde_json::from_value(serde_json::json!({ "path": path, "name": path })).unwrap()
    }

    #[test]
    fn global_sync_settings_move_to_the_active_vault_once() {
        let mut config = AppConfig {
            vaults: vec![vault("/a"), vault("/b")],
            active_vault: Some("/a".into()),
            sync_provider: Some("webdav".into()),
            webdav_url: Some("https://dav.example/a".into()),
            webdav_username: Some("me".into()),
            webdav_password: Some("secret".into()),
            sync_on_open: true,
            ..AppConfig::default()
        };
        assert!(migrate_global_sync_to_vault(&mut config));
        assert_eq!(
            config.vaults[0].webdav_url.as_deref(),
            Some("https://dav.example/a")
        );
        assert!(config.vaults[0].sync_on_open);
        // The global copy is gone, so nothing is left to hand out again.
        assert!(config.sync_provider.is_none() && config.webdav_url.is_none());
        assert!(config.webdav_username.is_none() && config.webdav_password.is_none());
        assert!(!config.sync_on_open);

        // Disabling sync on that vault stays disabled, and another vault inherits nothing.
        config.vaults[0].sync_provider = None;
        config.vaults[0].webdav_url = None;
        config.active_vault = Some("/b".into());
        assert!(!migrate_global_sync_to_vault(&mut config));
        assert!(config.vaults[0].webdav_url.is_none());
        assert!(config.vaults[1].webdav_url.is_none());
    }

    #[test]
    fn a_vault_with_its_own_sync_settings_keeps_them_and_the_global_copy_is_cleared() {
        let mut own = vault("/a");
        own.webdav_url = Some("https://dav.example/own".into());
        let mut config = AppConfig {
            vaults: vec![own],
            active_vault: Some("/a".into()),
            webdav_url: Some("https://dav.example/old".into()),
            ..AppConfig::default()
        };
        assert!(migrate_global_sync_to_vault(&mut config));
        assert_eq!(
            config.vaults[0].webdav_url.as_deref(),
            Some("https://dav.example/own")
        );
        assert!(config.webdav_url.is_none());
    }
}

#[cfg(test)]
mod open_file_tests {
    use super::opens_with_default_application;
    use std::path::Path;

    #[test]
    fn only_document_and_media_types_go_to_the_default_application() {
        for name in [
            "report.pdf",
            "Photo.JPG",
            "notes.md",
            "data.csv",
            "clip.mp4",
            "archive.tar.gz",
            "a b/c d.docx",
        ] {
            assert!(opens_with_default_application(Path::new(name)), "{name}");
        }
        // Anything the system could run, and anything unknown, is revealed in the file manager.
        for name in [
            "report.cmd",
            "report.bat",
            "setup.exe",
            "run.ps1",
            "x.vbs",
            "x.js",
            "x.lnk",
            "x.url",
            "x.msi",
            "x.scr",
            "x.hta",
            "x.jar",
            "run.sh",
            "app.desktop",
            "x.AppImage",
            "x.command",
            "x.app",
            "x.pkg",
            "page.html",
            "drawing.svg",
            "macro.docm",
            "noextension",
            "report.pdf.",
            "report.pdf.exe",
            ".hidden",
            "weird.xyz",
        ] {
            assert!(!opens_with_default_application(Path::new(name)), "{name}");
        }
    }
}

#[cfg(test)]
mod font_size_preference_tests {
    use super::*;

    #[test]
    fn current_size_becomes_the_preference_once() {
        let mut config = AppConfig {
            font_size: Some(18),
            ..AppConfig::default()
        };
        assert!(adopt_font_size_as_preference(&mut config));
        assert_eq!(config.preferred_font_size, Some(18));
        // A later zoom changes only the size in use.
        config.font_size = Some(22);
        assert!(!adopt_font_size_as_preference(&mut config));
        assert_eq!(config.preferred_font_size, Some(18));
    }

    #[test]
    fn nothing_is_adopted_without_a_saved_size() {
        let mut config = AppConfig::default();
        assert!(!adopt_font_size_as_preference(&mut config));
        assert_eq!(config.preferred_font_size, None);
    }
}

#[cfg(test)]
mod vault_runtime_tests {
    use super::*;
    use std::sync::{Arc, TryLockError};
    use std::time::{Duration, Instant};

    fn activate(state: &AppState, path: &str, index: Arc<SearchIndex>) {
        let mut search = state.search_index.lock().unwrap();
        let mut config = state.config.lock().unwrap();
        *search = Some(index);
        config.active_vault = Some(path.to_string());
    }

    fn wait_for_search_lock(state: &AppState) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match state.search_index.try_lock() {
                Err(TryLockError::WouldBlock) => return,
                Err(TryLockError::Poisoned(error)) => panic!("{error}"),
                Ok(_) => {}
            }
            assert!(
                Instant::now() < deadline,
                "runtime operation did not acquire search before config"
            );
            std::thread::yield_now();
        }
    }

    #[test]
    fn reopening_a_vault_reuses_the_index_retained_by_background_work() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("A").to_string_lossy().into_owned();
        let b = root.path().join("B").to_string_lossy().into_owned();
        operations::ensure_vault_structure(&a).unwrap();
        operations::ensure_vault_structure(&b).unwrap();
        let note = operations::create_note(&a, None, "Alpha").unwrap();
        let state = AppState::new(AppConfig::default());
        let first = state.search_index_for_vault(&a).unwrap();
        first.rebuild(&a).unwrap();
        activate(&state, &a, first.clone());

        let background_work = first;
        let second = state.search_index_for_vault(&b).unwrap();
        activate(&state, &b, second);
        let reopened = state.search_index_for_vault(&a).unwrap();
        assert_eq!(
            reopened.search("Alpha", 10, 0).unwrap().results[0].path,
            note.path
        );
        activate(&state, &a, reopened.clone());
        drop(background_work);
        state.search_index.lock().unwrap().take();
        drop(reopened);

        // Expired weak entries do not retain a writer or prevent a later open.
        let reopened_after_shutdown = state.search_index_for_vault(&a).unwrap();
        assert_eq!(
            reopened_after_shutdown
                .search("Alpha", 10, 0)
                .unwrap()
                .results[0]
                .path,
            note.path
        );
    }

    #[test]
    fn reindex_snapshot_cannot_mix_vaults_during_a_switch() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("A").to_string_lossy().into_owned();
        let b = root.path().join("B").to_string_lossy().into_owned();
        operations::ensure_vault_structure(&a).unwrap();
        operations::ensure_vault_structure(&b).unwrap();
        let alpha = operations::create_note(&a, None, "Alpha").unwrap();
        let beta = operations::create_note(&b, None, "Beta").unwrap();
        let state = Arc::new(AppState::new(AppConfig::default()));
        let first = state.search_index_for_vault(&a).unwrap();
        let second = state.search_index_for_vault(&b).unwrap();
        first.rebuild(&a).unwrap();
        second.rebuild(&b).unwrap();
        activate(&state, &a, first.clone());

        // Stop the snapshot at its config read, then queue a switch behind it.
        let config = state.config.lock().unwrap();
        let snapshot_state = state.clone();
        let snapshot = std::thread::spawn(move || snapshot_state.active_search().unwrap());
        wait_for_search_lock(&state);
        let switch_state = state.clone();
        let switch_index = second.clone();
        let switch = std::thread::spawn(move || activate(&switch_state, &b, switch_index));
        drop(config);
        let (index, vault_path) = snapshot.join().unwrap();
        switch.join().unwrap();
        index.rebuild(&vault_path).unwrap();

        assert_eq!(
            first.search("Alpha", 10, 0).unwrap().results[0].path,
            alpha.path
        );
        assert!(first.search("Beta", 10, 0).unwrap().results.is_empty());
        assert_eq!(
            second.search("Beta", 10, 0).unwrap().results[0].path,
            beta.path
        );
    }

    #[test]
    fn removing_a_vault_preserves_concurrent_settings_and_rolls_back_write_failure() {
        let root = tempfile::tempdir().unwrap();
        let vault = root.path().join("vault").to_string_lossy().into_owned();
        operations::ensure_vault_structure(&vault).unwrap();
        let app = tauri::test::mock_builder()
            .manage(AppState::new(AppConfig {
                active_vault: Some(vault.clone()),
                vaults: vec![VaultConfig {
                    path: vault.clone(),
                    name: "Vault".into(),
                    ..VaultConfig::default()
                }],
                ..AppConfig::default()
            }))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let state = app.state::<AppState>();
        let index = state.search_index_for_vault(&vault).unwrap();
        *state.search_index.lock().unwrap() = Some(index.clone());

        assert!(
            remove_vault_path(app.handle(), &state, vault.clone(), None, root.path(),).is_err()
        );
        let (retained_index, retained_path) = state.active_search().unwrap();
        assert!(Arc::ptr_eq(&retained_index, &index));
        assert_eq!(retained_path, vault);

        let config_path = root.path().join("app-config.json");
        let saved_path = config_path.clone();
        let handle = app.handle().clone();
        let mut config = state.config.lock().unwrap();
        let removal = std::thread::spawn(move || {
            let state = handle.state::<AppState>();
            remove_vault_path(&handle, &state, vault, None, &config_path)
        });
        wait_for_search_lock(&state);
        config.theme = "nord".into();
        drop(config);
        removal.join().unwrap().unwrap();

        assert!(state.search_index.lock().unwrap().is_none());
        let saved: AppConfig = serde_json::from_slice(&std::fs::read(saved_path).unwrap()).unwrap();
        assert_eq!(saved.theme, "nord");
        assert!(saved.active_vault.is_none());
        assert!(saved.vaults.is_empty());
        assert_eq!(state.config.lock().unwrap().theme, "nord");
    }
}

#[cfg(test)]
mod mutation_order_tests {
    use super::*;
    use futures::FutureExt;

    #[tokio::test]
    async fn concurrent_editors_reject_stale_baselines_and_accept_the_saved_revision() {
        let vault = tempfile::tempdir().unwrap();
        let root = vault.path().to_string_lossy().into_owned();
        operations::ensure_vault_structure(&root).unwrap();
        let entry = operations::create_note(&root, None, "Shared").unwrap();
        let initial = operations::read_note(&root, &entry.path).unwrap();
        let app = tauri::test::mock_builder()
            .manage(AppState::new(AppConfig {
                active_vault: Some(root.clone()),
                ..AppConfig::default()
            }))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let state = app.state::<AppState>();
        let held = state.note_save.lock().await;
        let mut first = Box::pin(save_note(
            app.state(),
            root.clone(),
            entry.path.clone(),
            initial.meta.clone(),
            "# Shared\n\nFirst editor's content".into(),
            initial.raw.clone(),
        ));
        let mut stale = Box::pin(save_note(
            app.state(),
            root.clone(),
            entry.path.clone(),
            initial.meta.clone(),
            "# Shared\n\nStale editor's content".into(),
            initial.raw,
        ));
        assert!(first.as_mut().now_or_never().is_none());
        assert!(stale.as_mut().now_or_never().is_none());
        drop(held);
        let accepted = first.await.unwrap();
        assert!(stale.await.is_err());
        assert_eq!(std::fs::read_to_string(&entry.path).unwrap(), accepted.raw);
        assert_eq!(accepted.content, "# Shared\n\nFirst editor's content");
        let subsequent = save_note(
            app.state(),
            root.clone(),
            entry.path.clone(),
            accepted.meta,
            "# Shared\n\nNext accepted edit".into(),
            accepted.raw,
        )
        .await
        .unwrap();
        assert_eq!(subsequent.content, "# Shared\n\nNext accepted edit");
        assert_eq!(
            std::fs::read_to_string(&entry.path).unwrap(),
            subsequent.raw
        );
    }

    #[tokio::test]
    async fn detached_history_quick_access_titles_and_graph_keep_their_origin() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let a = first
            .path()
            .join("AlphaVault")
            .to_string_lossy()
            .into_owned();
        let b = second
            .path()
            .join("BetaVault")
            .to_string_lossy()
            .into_owned();
        operations::ensure_vault_structure(&a).unwrap();
        operations::ensure_vault_structure(&b).unwrap();
        let alpha = operations::create_note(&a, None, "Alpha").unwrap();
        let beta = operations::create_note(&b, None, "Beta").unwrap();
        let alpha_raw = operations::read_note(&a, &alpha.path).unwrap().raw;
        operations::add_quick_access(&b, "Beta.md").unwrap();
        // The same ID may legitimately exist in a copied vault. Its history
        // must still be looked up using the window's explicit vault origin.
        crate::history::force_snapshot(&b, &alpha.meta.id, "Beta history", 20).unwrap();
        let app = tauri::test::mock_builder()
            .manage(AppState::new(AppConfig {
                active_vault: Some(a.clone()),
                vaults: vec![
                    VaultConfig {
                        path: a.clone(),
                        ..VaultConfig::default()
                    },
                    VaultConfig {
                        path: b.clone(),
                        ..VaultConfig::default()
                    },
                ],
                ..AppConfig::default()
            }))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let state = app.state::<AppState>();
        let held = state.note_save.lock().await;
        let mut snapshot = Box::pin(create_version(
            app.state(),
            a.clone(),
            alpha.path.clone(),
            alpha.meta.id.clone(),
        ));
        let mut adding = Box::pin(add_quick_access(app.state(), a.clone(), "Alpha.md".into()));
        assert!(snapshot.as_mut().now_or_never().is_none());
        assert!(adding.as_mut().now_or_never().is_none());
        state.config.lock().unwrap().active_vault = Some(b.clone());
        drop(held);
        snapshot.await.unwrap();
        adding.await.unwrap();

        let versions = get_note_versions(app.state(), a.clone(), alpha.meta.id.clone())
            .await
            .unwrap();
        assert_eq!(versions.len(), 1);
        let restored = get_note_version_content(
            app.state(),
            a.clone(),
            alpha.meta.id.clone(),
            versions[0].timestamp.clone(),
        )
        .await
        .unwrap();
        assert_eq!(restored, alpha_raw);
        let beta_versions = get_note_versions(app.state(), b.clone(), alpha.meta.id.clone())
            .await
            .unwrap();
        assert_eq!(
            get_note_version_content(
                app.state(),
                b.clone(),
                alpha.meta.id,
                beta_versions[0].timestamp.clone(),
            )
            .await
            .unwrap(),
            "Beta history"
        );

        let shortcuts = get_quick_access(app.state(), a.clone()).await.unwrap();
        assert_eq!(
            shortcuts
                .iter()
                .map(|note| note.path.as_str())
                .collect::<Vec<_>>(),
            [alpha.path.as_str()]
        );
        let titles = get_all_note_titles(app.state(), a.clone()).await.unwrap();
        assert_eq!(
            titles
                .iter()
                .map(|note| note.title.as_str())
                .collect::<Vec<_>>(),
            ["Alpha"]
        );
        let graph = get_graph_data(app.state(), a.clone()).await.unwrap();
        assert_eq!(
            graph
                .nodes
                .iter()
                .map(|note| note.path.as_str())
                .collect::<Vec<_>>(),
            [alpha.path.as_str()]
        );
        remove_quick_access(app.state(), a.clone(), "Alpha.md".into())
            .await
            .unwrap();
        assert!(get_quick_access(app.state(), a).await.unwrap().is_empty());
        let beta_shortcuts = get_quick_access(app.state(), b).await.unwrap();
        assert_eq!(
            beta_shortcuts
                .iter()
                .map(|note| note.path.as_str())
                .collect::<Vec<_>>(),
            [beta.path.as_str()]
        );
    }

    #[tokio::test]
    async fn queued_writes_and_detached_saves_keep_the_authorized_origin() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let a = first.path().to_string_lossy().into_owned();
        let b = second.path().to_string_lossy().into_owned();
        operations::ensure_vault_structure(&a).unwrap();
        operations::ensure_vault_structure(&b).unwrap();
        let alpha = operations::create_note(&a, None, "Shared").unwrap();
        let beta = operations::create_note(&b, None, "Shared").unwrap();
        let beta_before = std::fs::read(&beta.path).unwrap();
        let app = tauri::test::mock_builder()
            .manage(AppState::new(AppConfig {
                active_vault: Some(a.clone()),
                vaults: vec![
                    VaultConfig {
                        path: a.clone(),
                        ..VaultConfig::default()
                    },
                    VaultConfig {
                        path: b.clone(),
                        ..VaultConfig::default()
                    },
                ],
                ..AppConfig::default()
            }))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let state = app.state::<AppState>();
        let held = state.note_save.lock().await;
        let mut creating = Box::pin(create_note(app.state(), a.clone(), None, "Queued".into()));
        let mut saving = Box::pin(save_note(
            app.state(),
            a.clone(),
            alpha.path.clone(),
            alpha.meta.clone(),
            "# Shared\n\nQueued save".into(),
            std::fs::read_to_string(&alpha.path).unwrap(),
        ));
        assert!(creating.as_mut().now_or_never().is_none());
        assert!(saving.as_mut().now_or_never().is_none());
        state.config.lock().unwrap().active_vault = Some(b.clone());
        // Authorization fails before entering the write queue, not after disk access.
        let rejected = create_note(
            app.state(),
            outside.path().to_string_lossy().into_owned(),
            None,
            "Forbidden".into(),
        )
        .now_or_never()
        .unwrap();
        assert!(rejected.is_err());
        drop(held);
        let created = creating.await.unwrap();
        saving.await.unwrap();
        assert_eq!(Path::new(&created.path).parent(), Some(first.path()));
        assert!(!second.path().join("Queued.md").exists());
        assert_eq!(
            operations::read_note(&a, &alpha.path).unwrap().content,
            "# Shared\n\nQueued save"
        );
        assert_eq!(std::fs::read(&beta.path).unwrap(), beta_before);

        // A configured but inactive origin is valid for a later detached-window save.
        save_note(
            app.state(),
            a.clone(),
            alpha.path.clone(),
            alpha.meta,
            "# Shared\n\nDetached save".into(),
            std::fs::read_to_string(&alpha.path).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(
            read_note(
                app.handle().clone(),
                app.state(),
                a.clone(),
                alpha.path.clone()
            )
            .await
            .unwrap()
            .content,
            "# Shared\n\nDetached save"
        );
        assert!(
            read_note(app.handle().clone(), app.state(), b.clone(), alpha.path)
                .await
                .is_err()
        );
        assert_eq!(std::fs::read(&beta.path).unwrap(), beta_before);
    }

    #[tokio::test]
    async fn icon_imports_and_field_patches_serialize_with_cleanup_and_notebook_moves() {
        let vault = tempfile::tempdir().unwrap();
        let path = vault.path().to_string_lossy().into_owned();
        operations::ensure_vault_structure(&path).unwrap();
        operations::create_notebook(&path, None, "Projects").unwrap();
        operations::create_notebook(&path, Some("Projects"), "Child").unwrap();
        operations::create_notebook(&path, None, "Archive").unwrap();
        let app = tauri::test::mock_builder()
            .manage(AppState::new(AppConfig {
                active_vault: Some(path.clone()),
                ..AppConfig::default()
            }))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let state = app.state::<AppState>();
        let held = state.note_save.lock().await;
        let mut color = Box::pin(set_tag_style(
            app.state(),
            path.clone(),
            "Work".into(),
            TagStyleChange::Color(Some("#AABBCC".into())),
        ));
        let mut tag_import = Box::pin(import_tag_icon(
            app.state(),
            path.clone(),
            "work".into(),
            "same.png".into(),
            vec![1, 2, 3],
        ));
        let mut notebook_import = Box::pin(import_notebook_icon(
            app.state(),
            path.clone(),
            "Projects/Child".into(),
            "same.png".into(),
            vec![4, 5, 6],
        ));
        let mut scan = Box::pin(find_orphaned_attachments(app.state(), path.clone()));
        assert!(color.as_mut().now_or_never().is_none());
        assert!(tag_import.as_mut().now_or_never().is_none());
        assert!(notebook_import.as_mut().now_or_never().is_none());
        assert!(scan.as_mut().now_or_never().is_none());
        drop(held);
        assert_eq!(
            color.await.unwrap().unwrap().color.as_deref(),
            Some("#aabbcc")
        );
        let tag = tag_import.await.unwrap();
        let icon = notebook_import.await.unwrap();
        assert_eq!(tag.color.as_deref(), Some("#aabbcc"));
        assert!(scan.await.unwrap().is_empty());
        let tag_icon = tag.icon.unwrap();
        assert_ne!(icon, tag_icon);
        assert_eq!(std::fs::read(vault.path().join(&icon)).unwrap(), [4, 5, 6]);
        assert_eq!(
            std::fs::read(vault.path().join(&tag_icon)).unwrap(),
            [1, 2, 3]
        );
        let recolored = set_tag_style(
            app.state(),
            path.clone(),
            "WORK".into(),
            TagStyleChange::Color(Some("#112233".into())),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(recolored.icon.as_deref(), Some(tag_icon.as_str()));
        assert_eq!(recolored.color.as_deref(), Some("#112233"));
        assert_eq!(
            get_tag_styles(app.state(), path.clone()).await.unwrap()["Work"],
            recolored
        );

        let held = state.note_save.lock().await;
        let mut changing = Box::pin(set_notebook_icon(
            app.state(),
            path.clone(),
            "Projects".into(),
            Some("builtin:briefcase".into()),
        ));
        let mut renaming = Box::pin(rename_notebook(
            app.handle().clone(),
            app.state(),
            path.clone(),
            vault.path().join("Projects").to_string_lossy().into_owned(),
            "Renamed".into(),
        ));
        assert!(changing.as_mut().now_or_never().is_none());
        assert!(renaming.as_mut().now_or_never().is_none());
        drop(held);
        changing.await.unwrap();
        let renamed = renaming.await.unwrap();
        move_notebook(
            app.handle().clone(),
            app.state(),
            path.clone(),
            renamed,
            vault.path().join("Archive").to_string_lossy().into_owned(),
        )
        .await
        .unwrap();
        let icons = get_notebook_icons(app.state(), path.clone()).await.unwrap();
        assert_eq!(icons.get("Archive/Renamed/Child"), Some(&icon));
        assert_eq!(
            icons.get("Archive/Renamed").map(String::as_str),
            Some("builtin:briefcase")
        );
        assert!(!icons.contains_key("Projects/Child"));
        let names = [&icon, &tag_icon]
            .map(|relative| {
                Path::new(relative)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .to_vec();
        assert_eq!(
            trash_orphaned_attachments(app.state(), path.clone(), names)
                .await
                .unwrap(),
            0
        );

        state
            .syncing
            .store(true, std::sync::atomic::Ordering::Release);
        assert!(find_orphaned_attachments(app.state(), path.clone())
            .await
            .is_err());
        assert!(trash_orphaned_attachments(app.state(), path, Vec::new())
            .await
            .is_err());
        state
            .syncing
            .store(false, std::sync::atomic::Ordering::Release);
    }

    #[tokio::test]
    async fn note_creation_and_save_work_without_an_initialized_search_index() {
        let vault = tempfile::tempdir().unwrap();
        let vault_path = vault.path().to_string_lossy().into_owned();
        operations::ensure_vault_structure(&vault_path).unwrap();
        let app = tauri::test::mock_builder()
            .manage(AppState::new(AppConfig {
                active_vault: Some(vault_path.clone()),
                ..AppConfig::default()
            }))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let note = create_note(app.state(), vault_path.clone(), None, "Draft".into())
            .await
            .unwrap();
        save_note(
            app.state(),
            vault_path.clone(),
            note.path.clone(),
            note.meta,
            "# Draft\n\nSaved before search is ready.".into(),
            std::fs::read_to_string(&note.path).unwrap(),
        )
        .await
        .unwrap();
        let saved = operations::read_note(&vault_path, &note.path).unwrap();
        assert_eq!(saved.meta.title, "Draft");
        assert_eq!(saved.content, "# Draft\n\nSaved before search is ready.");
    }

    #[tokio::test]
    async fn move_and_trash_wait_for_pending_saves_and_keep_the_latest_content() {
        let vault = tempfile::tempdir().unwrap();
        let vault_path = vault.path().to_string_lossy().into_owned();
        let archive = vault.path().join("Archive");
        std::fs::create_dir(&archive).unwrap();
        let entry = operations::create_note(&vault_path, None, "Note").unwrap();
        let app = tauri::test::mock_builder()
            .manage(AppState::new(AppConfig {
                active_vault: Some(vault_path.clone()),
                ..AppConfig::default()
            }))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let state = app.state::<AppState>();

        let saving = state.note_save.lock().await;
        let mut moving = Box::pin(move_note(
            app.handle().clone(),
            app.state(),
            vault_path.clone(),
            entry.path.clone(),
            archive.to_string_lossy().into_owned(),
        ));
        assert!(moving.as_mut().now_or_never().is_none());
        operations::save_note(
            &vault_path,
            &entry.path,
            &entry.meta,
            "Latest saved text",
            &std::fs::read_to_string(&entry.path).unwrap(),
        )
        .unwrap();
        drop(saving);
        let moved_path = moving.await.unwrap();
        assert!(!Path::new(&entry.path).exists());
        let moved = operations::read_note(&vault_path, &moved_path).unwrap();
        assert_eq!(moved.content, "# Note\n\nLatest saved text");

        let saving = state.note_save.lock().await;
        let mut deleting = Box::pin(delete_note(
            app.state(),
            vault_path.clone(),
            moved_path.clone(),
        ));
        assert!(deleting.as_mut().now_or_never().is_none());
        operations::save_note(
            &vault_path,
            &moved_path,
            &moved.meta,
            "Latest text before trash",
            &moved.raw,
        )
        .unwrap();
        drop(saving);
        deleting.await.unwrap();
        assert!(!Path::new(&moved_path).exists());
        let trash = operations::get_trash_contents(&vault_path).unwrap();
        assert_eq!(trash.notes.len(), 1);
        let raw = std::fs::read_to_string(&trash.notes[0].path).unwrap();
        let (_, content) = crate::vault::frontmatter::parse_note(&raw, "Note.md");
        assert_eq!(content, "# Note\n\nLatest text before trash");
    }

    #[test]
    fn overdue_notification_time_validation_accepts_only_hh_mm() {
        assert!(is_valid_task_overdue_notification_time("00:00"));
        assert!(is_valid_task_overdue_notification_time("23:59"));
        assert!(!is_valid_task_overdue_notification_time("24:00"));
        assert!(!is_valid_task_overdue_notification_time("09:60"));
        assert!(!is_valid_task_overdue_notification_time("9:00"));
        assert!(!is_valid_task_overdue_notification_time("09:00:00"));
        assert!(!is_valid_task_overdue_notification_time("ab:cd"));
    }
}
