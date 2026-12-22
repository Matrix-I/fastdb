use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use ui_core::theme::Theme;

use super::{PropertySection, TableSubTab};

pub const MAX_PREFERENCES_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_WORKSPACE_BYTES: u64 = 16 * 1024 * 1024;

fn default_version() -> u32 {
    1
}

fn default_editor_font_size() -> f32 {
    13.0
}

fn default_fetch_size() -> usize {
    200
}

fn default_navigator_width() -> f32 {
    260.0
}

fn default_value_panel_width() -> f32 {
    300.0
}

fn default_subtab() -> TableSubTab {
    TableSubTab::Data
}

fn default_property_section() -> PropertySection {
    PropertySection::Columns
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    pub fn to_theme(self) -> Theme {
        match self {
            ThemeMode::Dark => Theme::dark(),
            ThemeMode::Light => Theme::light(),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Preferences {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default = "default_editor_font_size")]
    pub editor_font_size: f32,
    #[serde(default)]
    pub editor_font_family: Option<String>,
    #[serde(default = "default_fetch_size")]
    pub default_fetch_size: usize,
    #[serde(default)]
    pub keymap: HashMap<String, String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            version: default_version(),
            theme: ThemeMode::Dark,
            editor_font_size: default_editor_font_size(),
            editor_font_family: None,
            default_fetch_size: default_fetch_size(),
            keymap: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PersistedTab {
    Table {
        connection_id: Option<String>,
        schema: String,
        table: String,
        #[serde(default)]
        filter_sql: String,
        #[serde(default = "default_subtab")]
        active_subtab: TableSubTab,
        #[serde(default = "default_property_section")]
        active_property_section: PropertySection,
        #[serde(default = "default_fetch_size")]
        fetch_size: usize,
    },
    Script {
        connection_id: Option<String>,
        title: String,
        script_path: Option<PathBuf>,
        #[serde(default)]
        unsaved_text: Option<String>,
        #[serde(default = "default_true")]
        editor_focused: bool,
    },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WorkspaceSession {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub active_tab: usize,
    #[serde(default = "default_navigator_width")]
    pub navigator_width: f32,
    #[serde(default = "default_value_panel_width")]
    pub value_panel_width: f32,
    #[serde(default)]
    pub show_right_panels: bool,
    #[serde(default)]
    pub tabs: Vec<PersistedTab>,
}

impl WorkspaceSession {
    fn restored_navigator_width(&self) -> f32 {
        if self.navigator_width == 0.0 {
            return 0.0;
        }
        self.navigator_width.clamp(160.0, 800.0)
    }
}

impl Default for WorkspaceSession {
    fn default() -> Self {
        Self {
            version: default_version(),
            active_tab: 0,
            navigator_width: default_navigator_width(),
            value_panel_width: default_value_panel_width(),
            show_right_panels: false,
            tabs: Vec::new(),
        }
    }
}

pub fn preferences_path(config_dir: &Path) -> PathBuf {
    config_dir.join("preferences.json")
}

pub fn workspace_session_path(config_dir: &Path) -> PathBuf {
    config_dir.join("workspace-state.json")
}

pub fn load_preferences(config_dir: &Path) -> Preferences {
    let path = preferences_path(config_dir);
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!("Failed to open preferences at {}: {error}", path.display());
            }
            return Preferences::default();
        }
    };
    let mut bytes = Vec::new();
    if let Err(error) = file.take(MAX_PREFERENCES_BYTES + 1).read_to_end(&mut bytes) {
        tracing::warn!("Failed to read preferences: {error}");
        return Preferences::default();
    }
    if bytes.len() as u64 > MAX_PREFERENCES_BYTES {
        tracing::warn!("Preferences file exceeds size limit; using defaults");
        return Preferences::default();
    }
    serde_json::from_slice(&bytes).unwrap_or_else(|error| {
        tracing::warn!("Failed to parse preferences: {error}; using defaults");
        Preferences::default()
    })
}

pub fn save_preferences(config_dir: &Path, prefs: &Preferences) -> anyhow::Result<()> {
    let path = preferences_path(config_dir);
    let bytes = serde_json::to_vec_pretty(prefs)?;
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_PREFERENCES_BYTES,
        "Preferences data exceeds size limit"
    );
    std::fs::create_dir_all(config_dir)?;
    let mut temporary = tempfile::NamedTempFile::new_in(config_dir)?;
    temporary.write_all(&bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(&path)?;
    Ok(())
}

pub fn load_workspace_session(config_dir: &Path) -> Option<WorkspaceSession> {
    let path = workspace_session_path(config_dir);
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(
                    "Failed to open workspace session at {}: {error}",
                    path.display()
                );
            }
            return None;
        }
    };
    let mut bytes = Vec::new();
    if let Err(error) = file.take(MAX_WORKSPACE_BYTES + 1).read_to_end(&mut bytes) {
        tracing::warn!("Failed to read workspace session: {error}");
        return None;
    }
    if bytes.len() as u64 > MAX_WORKSPACE_BYTES {
        tracing::warn!("Workspace session file exceeds size limit");
        return None;
    }
    match serde_json::from_slice(&bytes) {
        Ok(session) => Some(session),
        Err(error) => {
            tracing::warn!("Failed to parse workspace session: {error}");
            None
        }
    }
}

pub fn save_workspace_session(config_dir: &Path, session: &WorkspaceSession) -> anyhow::Result<()> {
    let path = workspace_session_path(config_dir);
    let bytes = serde_json::to_vec_pretty(session)?;
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_WORKSPACE_BYTES,
        "Workspace session data exceeds size limit"
    );
    std::fs::create_dir_all(config_dir)?;
    let mut temporary = tempfile::NamedTempFile::new_in(config_dir)?;
    temporary.write_all(&bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(&path)?;
    Ok(())
}

use super::{Context, NAVIGATOR_DEFAULT_WIDTH, ScriptFile, TabState, Workspace};
use std::sync::Arc;

/// How a script tab whose file cannot be read at startup is restored. A failed read is never
/// treated as an empty script: autosave would then replace the file with the tab's text.
enum UnreadableScript {
    /// No text to keep: an empty tab on the same path that takes no input and is never saved
    Locked,
    /// The unsaved text is written to this unused path, away from the file that was not read
    Recovered(PathBuf),
    /// The file is gone, so the unsaved text can be saved to its path again
    Missing,
}

impl UnreadableScript {
    fn new(
        path: &Path,
        error: &std::io::Error,
        unsaved_text: &str,
        used: &HashSet<PathBuf>,
    ) -> Self {
        if unsaved_text.is_empty() {
            Self::Locked
        } else if error.kind() == std::io::ErrorKind::NotFound {
            Self::Missing
        } else {
            Self::Recovered(recovered_path(path, used))
        }
    }

    fn message(&self, path: &Path, error: &std::io::Error) -> String {
        let failure = format!("Cannot read {}: {error}", path.display());
        match self {
            Self::Locked => format!(
                "{failure}. The file was not changed and this tab is locked: close it and open \
                 the script again once it can be read."
            ),
            Self::Recovered(target) => format!(
                "{failure}. The file was not changed; the unsaved text is kept in this tab as {}.",
                target.display()
            ),
            Self::Missing => {
                format!(
                    "{failure}. The file is missing; the unsaved text will be saved to it again."
                )
            }
        }
    }
}

/// First of `<stem>-recovered.sql`, `<stem>-recovered-2.sql`, ... next to `path` that neither
/// exists nor is in `used`. A path that cannot be checked counts as free, so the search ends.
fn recovered_path(path: &Path, used: &HashSet<PathBuf>) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let mut number = 1u64;
    loop {
        let name = match number {
            1 => format!("{stem}-recovered.sql"),
            _ => format!("{stem}-recovered-{number}.sql"),
        };
        let candidate = path.with_file_name(name);
        if !used.contains(&candidate) && std::fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
        number += 1;
    }
}

/// Loads the saved session and rebuilds its script tabs, keyed by their index in
/// `WorkspaceSession::tabs`. The caller assigns the tab ids. A draft recovered from an
/// unreadable script is written to its new file and the stored session is pointed at that
/// file: autosave updates only the file, so after a crash a draft left in the session would
/// replace the newer text.
fn restore_script_tabs(
    config_dir: &Path,
    theme: &Theme,
    preferences: &Preferences,
    mut cache_for: impl FnMut(&str) -> Arc<sql_intel::SchemaCache>,
) -> Option<(WorkspaceSession, HashMap<usize, TabState>)> {
    let mut session = load_workspace_session(config_dir)?;
    // Paths the restored tabs save to, so that no two tabs share one
    let mut used: HashSet<PathBuf> = session
        .tabs
        .iter()
        .filter_map(|tab| match tab {
            PersistedTab::Script { script_path, .. } => script_path.clone(),
            PersistedTab::Table { .. } => None,
        })
        .collect();
    let mut scripts = HashMap::new();
    let mut session_changed = false;
    for (index, tab) in session.tabs.iter_mut().enumerate() {
        let PersistedTab::Script {
            connection_id,
            title,
            script_path,
            unsaved_text,
            editor_focused,
        } = tab
        else {
            continue;
        };
        let conn_id = connection_id.clone().unwrap_or_default();
        let cache = if !conn_id.is_empty() {
            cache_for(&conn_id)
        } else {
            Arc::new(sql_intel::SchemaCache::new().expect("schema cache"))
        };
        let mut script_file = ScriptFile {
            name: title.clone(),
            connection_id: conn_id,
            path: script_path.clone().unwrap_or_default(),
            modified: std::time::SystemTime::now(),
            preview: String::new(),
        };
        let mut draft = unsaved_text.clone();
        let mut locked = false;
        let mut read_error = None;
        // A temporary tab has no file, stored as no path or as an empty one
        let disk_text = if script_file.path.as_os_str().is_empty() {
            String::new()
        } else {
            match std::fs::read_to_string(&script_file.path) {
                Ok(text) => text,
                Err(error) => {
                    let outcome = UnreadableScript::new(
                        &script_file.path,
                        &error,
                        draft.as_deref().unwrap_or_default(),
                        &used,
                    );
                    let mut message = outcome.message(&script_file.path, &error);
                    let mut saved_draft = None;
                    match outcome {
                        UnreadableScript::Locked => {
                            draft = None;
                            locked = true;
                        }
                        UnreadableScript::Recovered(target) => {
                            script_file.name = target
                                .file_stem()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into();
                            let text = draft.as_deref().unwrap_or_default();
                            match super::script_saves::atomic_write(&target, text) {
                                Ok(()) => {
                                    saved_draft = draft.take();
                                    *unsaved_text = None;
                                }
                                Err(error) => {
                                    message.push_str(&format!(" The copy is not saved: {error}"));
                                }
                            }
                            *title = script_file.name.clone();
                            *script_path = Some(target.clone());
                            session_changed = true;
                            used.insert(target.clone());
                            script_file.path = target;
                        }
                        UnreadableScript::Missing => {}
                    }
                    read_error = Some(message);
                    saved_draft.unwrap_or_default()
                }
            }
        };
        // A draft that is in no file has no disk text to undo to: the draft itself is the start
        let only_draft = draft.as_deref().filter(|_| read_error.is_some());
        let initial = only_draft.unwrap_or(&disk_text);
        let mut t = TabState::script(0, &script_file, initial, theme.clone(), cache);
        if only_draft.is_some() {
            t.saved_text.clear();
            t.saved_revision = None;
        } else if let Some(unsaved) = &draft
            && *unsaved != disk_text
        {
            let len = t.editor.buffer.text().len();
            t.editor.buffer.replace_range(0, len, unsaved);
        }
        // Blocks typing, autosave, Rename and Delete, which would all write this empty text
        // over the file. Only a clean tab may stay busy: Quit waits for dirty ones.
        t.file_busy = locked;
        t.current_result.last_error = read_error;
        t.editor.font_size = preferences.editor_font_size;
        t.editor.font_family = preferences.editor_font_family.clone();
        t.editor_focused = *editor_focused;
        scripts.insert(index, t);
    }
    if session_changed && let Err(error) = save_workspace_session(config_dir, &session) {
        tracing::warn!("Failed to save workspace session: {error}");
    }
    Some((session, scripts))
}

impl Workspace {
    pub(super) fn restore_session(&mut self, cx: &mut Context<Self>) {
        let config_dir = platform_hal::paths::config_dir();
        let restored = restore_script_tabs(&config_dir, &self.theme, &self.preferences, |owner| {
            self.connections.session_mut(owner).schema_cache.clone()
        });
        let Some((session, mut scripts)) = restored else {
            return;
        };
        self.layout.navigator_width = session.restored_navigator_width();
        self.layout.value_panel_width = session.value_panel_width.clamp(180.0, 1000.0);
        self.layout.show_right_panels = session.show_right_panels;

        for (index, tab) in session.tabs.into_iter().enumerate() {
            match tab {
                PersistedTab::Table {
                    connection_id,
                    schema,
                    table,
                    filter_sql,
                    active_subtab,
                    active_property_section,
                    fetch_size,
                } => {
                    let Some(ref conn_id) = connection_id else {
                        continue;
                    };
                    if !self
                        .connections
                        .saved_connections
                        .iter()
                        .any(|c| &c.id == conn_id)
                    {
                        continue;
                    }
                    let id = self.allocate_tab_id();
                    let cache = self.connections.session_mut(conn_id).schema_cache.clone();
                    let mut t = TabState::table(id, &schema, &table, self.theme.clone(), cache);
                    t.connection_id = Some(conn_id.clone());
                    t.filter_sql = filter_sql;
                    t.current_result.fetch.size = fetch_size;
                    t.current_result.fetch.size_text = fetch_size.to_string();
                    t.active_subtab = active_subtab;
                    t.active_property_section = active_property_section;
                    self.tabs.push(t);
                }
                PersistedTab::Script { .. } => {
                    let Some(mut t) = scripts.remove(&index) else {
                        continue;
                    };
                    t.id = self.allocate_tab_id();
                    self.tabs.push(t);
                }
            }
        }

        if !self.tabs.is_empty() {
            self.active_tab = session.active_tab.min(self.tabs.len() - 1);
            self.tab_scroll.scroll_to_item(self.active_tab);
        }
        cx.notify();
    }

    pub(super) fn save_session(&self) {
        let config_dir = platform_hal::paths::config_dir();
        let tabs = self
            .tabs
            .iter()
            .filter_map(|tab| {
                if let (Some(schema), Some(table)) = (&tab.schema_name, &tab.table_name) {
                    Some(PersistedTab::Table {
                        connection_id: tab.connection_id.clone(),
                        schema: schema.clone(),
                        table: table.clone(),
                        filter_sql: tab.filter_sql.clone(),
                        active_subtab: tab.active_subtab,
                        active_property_section: tab.active_property_section,
                        fetch_size: tab.current_result.fetch.size,
                    })
                } else if tab.is_script() {
                    let unsaved_text = if tab.is_dirty() {
                        Some(tab.editor.buffer.text())
                    } else {
                        None
                    };
                    Some(PersistedTab::Script {
                        connection_id: tab.connection_id.clone(),
                        title: tab.title.clone(),
                        script_path: tab.script_path.clone(),
                        unsaved_text,
                        editor_focused: tab.editor_focused,
                    })
                } else {
                    None
                }
            })
            .collect();

        let session = WorkspaceSession {
            version: 1,
            active_tab: self.active_tab,
            navigator_width: self.layout.navigator_width,
            value_panel_width: self.layout.value_panel_width,
            show_right_panels: self.layout.show_right_panels,
            tabs,
        };

        if let Err(error) = save_workspace_session(&config_dir, &session) {
            tracing::warn!("Failed to save workspace session: {error}");
        }
    }

    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        let new_mode = match self.preferences.theme {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        };
        self.set_theme_mode(new_mode, cx);
    }

    pub fn set_theme_mode(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        self.preferences.theme = mode;
        self.theme = mode.to_theme();
        self.panes = None;
        for tab in &mut self.tabs {
            tab.editor.theme = self.theme.clone();
            tab.current_result.grid.theme = self.theme.clone();
        }
        let config_dir = platform_hal::paths::config_dir();
        if let Err(error) = save_preferences(&config_dir, &self.preferences) {
            tracing::warn!("Failed to save preferences: {error}");
        }
        cx.notify();
    }

    pub fn zoom_in_editor(&mut self, cx: &mut Context<Self>) {
        self.set_editor_font_size(self.preferences.editor_font_size + 1.0, cx);
    }

    pub fn zoom_out_editor(&mut self, cx: &mut Context<Self>) {
        self.set_editor_font_size(self.preferences.editor_font_size - 1.0, cx);
    }

    pub fn reset_editor_zoom(&mut self, cx: &mut Context<Self>) {
        self.set_editor_font_size(default_editor_font_size(), cx);
    }

    pub fn set_editor_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        let size = size.clamp(9.0, 32.0);
        self.preferences.editor_font_size = size;
        for tab in &mut self.tabs {
            tab.editor
                .set_font(size, self.preferences.editor_font_family.clone());
        }
        let config_dir = platform_hal::paths::config_dir();
        if let Err(error) = save_preferences(&config_dir, &self.preferences) {
            tracing::warn!("Failed to save preferences: {error}");
        }
        cx.notify();
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        if self.layout.navigator_width > 0.0 {
            self.layout.navigator_width = 0.0;
        } else {
            self.layout.navigator_width = NAVIGATOR_DEFAULT_WIDTH;
        }
        self.save_session();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_roundtrip_preserves_theme_and_font_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let mut prefs = Preferences {
            theme: ThemeMode::Light,
            editor_font_size: 16.0,
            editor_font_family: Some("JetBrains Mono".into()),
            default_fetch_size: 500,
            ..Default::default()
        };
        prefs
            .keymap
            .insert("toggle_theme".into(), "cmd-shift-t".into());

        save_preferences(dir.path(), &prefs).unwrap();

        let loaded = load_preferences(dir.path());
        assert_eq!(loaded.theme, ThemeMode::Light);
        assert_eq!(loaded.editor_font_size, 16.0);
        assert_eq!(loaded.editor_font_family.as_deref(), Some("JetBrains Mono"));
        assert_eq!(loaded.default_fetch_size, 500);
        assert_eq!(
            loaded.keymap.get("toggle_theme").map(String::as_str),
            Some("cmd-shift-t")
        );
    }

    #[test]
    fn preferences_missing_file_returns_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = load_preferences(dir.path());
        assert_eq!(loaded.theme, ThemeMode::Dark);
        assert_eq!(loaded.editor_font_size, 13.0);
        assert_eq!(loaded.default_fetch_size, 200);
    }

    #[test]
    fn workspace_session_restores_navigator_visibility_and_width() {
        let dir = tempfile::tempdir().unwrap();
        for (saved_width, restored_width) in
            [(0.0, 0.0), (320.0, 320.0), (80.0, 160.0), (900.0, 800.0)]
        {
            let session = WorkspaceSession {
                navigator_width: saved_width,
                ..Default::default()
            };
            save_workspace_session(dir.path(), &session).unwrap();
            let loaded = load_workspace_session(dir.path()).expect("session should load");
            assert_eq!(loaded.restored_navigator_width(), restored_width);
        }
    }

    #[test]
    fn workspace_session_roundtrip_preserves_tabs_and_layout() {
        let dir = tempfile::tempdir().unwrap();
        let session = WorkspaceSession {
            version: 1,
            active_tab: 1,
            navigator_width: 320.0,
            value_panel_width: 400.0,
            show_right_panels: true,
            tabs: vec![
                PersistedTab::Table {
                    connection_id: Some("pg-prod".into()),
                    schema: "public".into(),
                    table: "orders".into(),
                    filter_sql: "status = 'active'".into(),
                    active_subtab: TableSubTab::Data,
                    active_property_section: PropertySection::Columns,
                    fetch_size: 500,
                },
                PersistedTab::Script {
                    connection_id: Some("pg-prod".into()),
                    title: "analysis.sql".into(),
                    script_path: Some(PathBuf::from("/tmp/analysis.sql")),
                    unsaved_text: Some("SELECT * FROM orders;".into()),
                    editor_focused: true,
                },
            ],
        };

        save_workspace_session(dir.path(), &session).unwrap();

        let loaded = load_workspace_session(dir.path()).expect("session should load");
        assert_eq!(loaded.active_tab, 1);
        assert_eq!(loaded.navigator_width, 320.0);
        assert_eq!(loaded.value_panel_width, 400.0);
        assert!(loaded.show_right_panels);
        assert_eq!(loaded.tabs.len(), 2);

        match &loaded.tabs[0] {
            PersistedTab::Table {
                schema,
                table,
                filter_sql,
                fetch_size,
                ..
            } => {
                assert_eq!(schema, "public");
                assert_eq!(table, "orders");
                assert_eq!(filter_sql, "status = 'active'");
                assert_eq!(*fetch_size, 500);
            }
            _ => panic!("Expected Table tab"),
        }

        match &loaded.tabs[1] {
            PersistedTab::Script {
                title,
                unsaved_text,
                editor_focused,
                ..
            } => {
                assert_eq!(title, "analysis.sql");
                assert_eq!(unsaved_text.as_deref(), Some("SELECT * FROM orders;"));
                assert!(*editor_focused);
            }
            _ => panic!("Expected Script tab"),
        }
    }

    #[test]
    fn workspace_session_missing_file_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_workspace_session(dir.path()).is_none());
    }

    #[test]
    fn preferences_corrupt_file_returns_defaults() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(preferences_path(dir.path()), b"not json content").unwrap();
        let loaded = load_preferences(dir.path());
        assert_eq!(loaded.theme, ThemeMode::Dark);
        assert_eq!(loaded.editor_font_size, 13.0);
    }

    #[test]
    fn workspace_session_corrupt_file_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(workspace_session_path(dir.path()), b"{ invalid json:").unwrap();
        assert!(load_workspace_session(dir.path()).is_none());
    }

    #[test]
    fn preferences_clamps_font_size() {
        let prefs = Preferences {
            editor_font_size: 5.0,
            ..Default::default()
        };
        assert_eq!(prefs.editor_font_size.clamp(9.0, 32.0), 9.0);
        let prefs2 = Preferences {
            editor_font_size: 50.0,
            ..Default::default()
        };
        assert_eq!(prefs2.editor_font_size.clamp(9.0, 32.0), 32.0);
    }

    #[test]
    fn restored_session_does_not_execute_sql_or_restore_live_transactions() {
        let dir = tempfile::tempdir().unwrap();
        let session = WorkspaceSession {
            version: 1,
            active_tab: 0,
            navigator_width: 280.0,
            value_panel_width: 320.0,
            show_right_panels: false,
            tabs: vec![
                PersistedTab::Table {
                    connection_id: Some("test-conn".into()),
                    schema: "public".into(),
                    table: "users".into(),
                    filter_sql: "active = 1".into(),
                    active_subtab: TableSubTab::Data,
                    active_property_section: PropertySection::Columns,
                    fetch_size: 150,
                },
                PersistedTab::Script {
                    connection_id: Some("test-conn".into()),
                    title: "scratch.sql".into(),
                    script_path: None,
                    unsaved_text: Some("SELECT 1;".into()),
                    editor_focused: true,
                },
            ],
        };
        save_workspace_session(dir.path(), &session).unwrap();

        let loaded = load_workspace_session(dir.path()).unwrap();
        assert_eq!(loaded.tabs.len(), 2);

        let cache = Arc::new(sql_intel::SchemaCache::new().unwrap());

        // 1. Table tab:
        let table_tab = TabState::table(1, "public", "users", Theme::dark(), cache.clone());
        assert!(table_tab.current_result.grid.pager.is_none());
        assert_eq!(table_tab.transaction_state, "Idle");

        // 2. Script tab:
        let script_file = ScriptFile {
            name: "scratch.sql".into(),
            connection_id: "test-conn".into(),
            path: PathBuf::from("/tmp/scratch.sql"),
            modified: std::time::SystemTime::now(),
            preview: String::new(),
        };
        let mut script_tab = TabState::script(2, &script_file, "", Theme::dark(), cache);
        let len = script_tab.editor.buffer.text().len();
        script_tab.editor.buffer.replace_range(0, len, "SELECT 1;");
        assert_eq!(script_tab.transaction_state, "Idle");
        assert!(script_tab.is_dirty());
        assert_eq!(script_tab.editor.buffer.text(), "SELECT 1;");
    }

    /// Saves a session with one script tab over a file holding `disk`, then restores it.
    fn restore_one_script(
        dir: &Path,
        disk: &[u8],
        unsaved_text: Option<&str>,
    ) -> (PathBuf, TabState) {
        let path = dir.join("Script-1.sql");
        std::fs::write(&path, disk).unwrap();
        let tab = restore_scripts(dir, &[(Some(&path), unsaved_text)]).remove(0);
        (path, tab)
    }

    /// Saves a session with these script tabs (path, unsaved text), then restores them in order.
    fn restore_scripts(dir: &Path, tabs: &[(Option<&Path>, Option<&str>)]) -> Vec<TabState> {
        let session = WorkspaceSession {
            tabs: tabs
                .iter()
                .map(|(path, unsaved_text)| PersistedTab::Script {
                    connection_id: Some("owner".into()),
                    title: "Script-1".into(),
                    script_path: path.map(Into::into),
                    unsaved_text: unsaved_text.map(Into::into),
                    editor_focused: true,
                })
                .collect(),
            ..Default::default()
        };
        save_workspace_session(dir, &session).unwrap();
        let mut scripts = restore_again(dir);
        (0..tabs.len())
            .map(|index| scripts.remove(&index).expect("the tab must not vanish"))
            .collect()
    }

    /// Launches from the session file already in `dir`.
    fn restore_again(dir: &Path) -> HashMap<usize, TabState> {
        restore_script_tabs(dir, &Theme::dark(), &Preferences::default(), |_| {
            Arc::new(sql_intel::SchemaCache::new().unwrap())
        })
        .unwrap()
        .1
    }

    /// An empty tab that cannot write to `path` but keeps it for the next launch
    fn assert_locked(tab: &mut TabState, path: &Path) {
        type_into(tab, "x");
        assert_eq!(tab.editor.buffer.text(), "");
        assert!(tab.file_busy);
        // `save_session` stores unsaved text only for dirty tabs, so the tab persists unchanged
        assert!(!tab.is_dirty());
        assert_eq!(tab.script_path.as_deref(), Some(path));
        assert_eq!(tab.title, "Script-1");
        let error = tab.current_result.last_error.as_deref().unwrap();
        assert!(
            error.starts_with(&format!("Cannot read {}: ", path.display())),
            "{error}"
        );
        assert!(error.contains("locked"), "{error}");
    }

    /// Types into the tab as the key router does: a busy tab takes no input.
    fn type_into(tab: &mut TabState, text: &str) {
        if !tab.file_busy {
            tab.editor.insert_text(text);
        }
    }

    /// Writes what `Workspace::save_then` would write for this tab (autosave, run, close, quit).
    fn save_dirty_tab(tab: &TabState) {
        if !tab.file_busy
            && tab.is_dirty()
            && let Some(path) = &tab.script_path
        {
            let _ = crate::workspace::script_saves::atomic_write(path, &tab.editor.buffer.text());
        }
    }

    const NOT_UTF8: &[u8] = b"SELECT 1; -- \xff\xfe";

    #[test]
    fn restoring_an_unreadable_script_reports_the_error() {
        let dir = tempfile::tempdir().unwrap();
        let (_, tab) = restore_one_script(dir.path(), NOT_UTF8, None);
        assert!(
            tab.current_result.last_error.is_some(),
            "the failed read is silent and the tab shows {:?}",
            tab.editor.buffer.text()
        );
    }

    #[test]
    fn editing_a_tab_restored_from_an_unreadable_script_keeps_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let (path, mut tab) = restore_one_script(dir.path(), NOT_UTF8, None);
        type_into(&mut tab, "x");
        save_dirty_tab(&tab);
        assert_eq!(std::fs::read(&path).unwrap(), NOT_UTF8);
    }

    #[test]
    fn unsaved_text_over_an_unreadable_script_is_kept_with_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let (_, tab) = restore_one_script(dir.path(), NOT_UTF8, Some("SELECT 2;"));
        assert_eq!(tab.editor.buffer.text(), "SELECT 2;");
        assert!(
            tab.current_result.last_error.is_some(),
            "the failed read is silent"
        );
    }

    #[test]
    fn unsaved_text_over_an_unreadable_script_does_not_replace_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let (path, tab) = restore_one_script(dir.path(), NOT_UTF8, Some("SELECT 2;"));
        save_dirty_tab(&tab);
        assert_eq!(std::fs::read(&path).unwrap(), NOT_UTF8);
    }

    #[test]
    fn a_readable_script_is_restored_clean_and_saves_to_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let (path, mut tab) = restore_one_script(dir.path(), "SELECT 'é';".as_bytes(), None);
        assert_eq!(tab.editor.buffer.text(), "SELECT 'é';");
        assert_eq!(tab.current_result.last_error, None);
        assert!(!tab.is_dirty());
        type_into(&mut tab, "-- ");
        save_dirty_tab(&tab);
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("-- "));
        assert_eq!(saved, tab.editor.buffer.text());
    }

    #[test]
    fn unsaved_text_over_a_readable_script_is_restored_dirty_and_saves_to_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let (path, tab) = restore_one_script(dir.path(), b"SELECT 1;", Some("SELECT 2;"));
        assert_eq!(tab.editor.buffer.text(), "SELECT 2;");
        assert_eq!(tab.saved_text, "SELECT 1;");
        assert_eq!(tab.current_result.last_error, None);
        assert!(tab.is_dirty());
        save_dirty_tab(&tab);
        assert_eq!(std::fs::read(&path).unwrap(), b"SELECT 2;");
    }

    #[test]
    fn unsaved_text_equal_to_the_script_is_restored_clean() {
        let dir = tempfile::tempdir().unwrap();
        let (_, tab) = restore_one_script(dir.path(), b"SELECT 1;", Some("SELECT 1;"));
        assert_eq!(tab.editor.buffer.text(), "SELECT 1;");
        assert!(!tab.is_dirty());
    }

    #[test]
    fn an_unreadable_script_without_unsaved_text_is_locked_on_its_path() {
        let dir = tempfile::tempdir().unwrap();
        for unsaved in [None, Some("")] {
            let (path, mut tab) = restore_one_script(dir.path(), NOT_UTF8, unsaved);
            assert_locked(&mut tab, &path);
            save_dirty_tab(&tab);
            assert_eq!(std::fs::read(&path).unwrap(), NOT_UTF8);
        }
    }

    #[test]
    fn a_missing_script_without_unsaved_text_is_locked_and_not_created() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Script-1.sql");
        let mut tab = restore_scripts(dir.path(), &[(Some(&path), None)]).remove(0);
        assert_locked(&mut tab, &path);
        save_dirty_tab(&tab);
        assert!(!path.exists());
    }

    #[test]
    fn unsaved_text_of_a_missing_script_is_saved_to_its_path_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Script-1.sql");
        let tab = restore_scripts(dir.path(), &[(Some(&path), Some("SELECT 2;"))]).remove(0);
        assert_eq!(tab.title, "Script-1");
        assert_eq!(tab.script_path.as_deref(), Some(path.as_path()));
        assert!(tab.is_dirty() && !tab.file_busy);
        let error = tab.current_result.last_error.as_deref().unwrap();
        assert!(error.contains("missing"), "{error}");
        save_dirty_tab(&tab);
        assert_eq!(std::fs::read(&path).unwrap(), b"SELECT 2;");
    }

    #[test]
    fn unsaved_text_over_an_unreadable_script_is_saved_to_a_recovered_file() {
        let dir = tempfile::tempdir().unwrap();
        let (path, tab) = restore_one_script(dir.path(), NOT_UTF8, Some("SELECT 2;"));
        let recovered = dir.path().join("Script-1-recovered.sql");
        assert_eq!(tab.title, "Script-1-recovered");
        assert_eq!(tab.script_path.as_ref(), Some(&recovered));
        assert!(!tab.is_dirty() && !tab.file_busy);
        let error = tab.current_result.last_error.as_deref().unwrap();
        assert!(
            error.starts_with(&format!("Cannot read {}: ", path.display())),
            "{error}"
        );
        assert!(error.contains("Script-1-recovered.sql"), "{error}");
        assert_eq!(std::fs::read(&recovered).unwrap(), b"SELECT 2;");
        assert_eq!(std::fs::read(&path).unwrap(), NOT_UTF8);
    }

    #[test]
    fn a_directory_at_the_script_path_is_handled_like_any_unreadable_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Script-1.sql");
        std::fs::create_dir(&path).unwrap();
        let mut tabs = restore_scripts(
            dir.path(),
            &[(Some(&path), None), (Some(&path), Some("SELECT 2;"))],
        );
        assert_locked(&mut tabs[0], &path);
        assert_eq!(tabs[1].editor.buffer.text(), "SELECT 2;");
        assert_eq!(
            tabs[1].script_path,
            Some(dir.path().join("Script-1-recovered.sql"))
        );
        save_dirty_tab(&tabs[1]);
        assert!(path.is_dir());
    }

    #[test]
    fn recovered_text_never_takes_a_path_on_disk_or_of_another_tab() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Script-1.sql");
        let taken = dir.path().join("Script-1-recovered.sql");
        let open = dir.path().join("Script-1-recovered-2.sql");
        std::fs::write(&path, NOT_UTF8).unwrap();
        std::fs::write(&taken, "SELECT 'kept';").unwrap();
        // The tab on `open` comes last and its file does not exist yet
        let tabs = restore_scripts(
            dir.path(),
            &[
                (Some(&path), Some("SELECT 2;")),
                (Some(&path), Some("SELECT 3;")),
                (Some(&open), Some("SELECT 4;")),
            ],
        );
        let paths: Vec<_> = tabs.iter().map(|tab| tab.script_path.clone()).collect();
        assert_eq!(
            paths,
            [
                Some(dir.path().join("Script-1-recovered-3.sql")),
                Some(dir.path().join("Script-1-recovered-4.sql")),
                Some(open),
            ]
        );
        tabs.iter().for_each(save_dirty_tab);
        assert_eq!(std::fs::read(&taken).unwrap(), b"SELECT 'kept';");
        assert_eq!(std::fs::read(&path).unwrap(), NOT_UTF8);
    }

    #[test]
    fn a_script_tab_without_a_file_is_restored_without_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let tabs = restore_scripts(
            dir.path(),
            &[
                (None, None),
                (Some(Path::new("")), None),
                (Some(Path::new("")), Some("SELECT 1;")),
            ],
        );
        for tab in &tabs {
            assert_eq!(tab.current_result.last_error, None);
            assert!(!tab.file_busy);
        }
        assert_eq!(tabs[2].editor.buffer.text(), "SELECT 1;");
    }

    /// Undo must not reach a state before the restored draft; `saved` is whether restoring
    /// already wrote it, and otherwise only a save makes the tab clean.
    fn assert_draft_survives_undo(mut tab: TabState, saved: bool) {
        tab.editor.undo();
        assert_eq!(tab.editor.buffer.text(), "SELECT 2;");
        assert_eq!(tab.is_dirty(), !saved);
        type_into(&mut tab, "x");
        tab.editor.undo();
        assert_eq!(tab.editor.buffer.text(), "SELECT 2;");
        assert!(tab.is_dirty());
        tab.mark_saved(tab.editor.buffer.revision(), tab.editor.buffer.text());
        assert!(!tab.is_dirty());
    }

    #[test]
    fn undo_keeps_a_recovered_draft() {
        let dir = tempfile::tempdir().unwrap();
        let (_, tab) = restore_one_script(dir.path(), NOT_UTF8, Some("SELECT 2;"));
        assert_draft_survives_undo(tab, true);
    }

    #[test]
    fn undo_keeps_the_draft_of_a_missing_script() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Script-1.sql");
        let tab = restore_scripts(dir.path(), &[(Some(&path), Some("SELECT 2;"))]).remove(0);
        assert_draft_survives_undo(tab, false);
    }

    #[test]
    fn a_restored_draft_is_clean_once_saved_without_an_edit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Script-1.sql");
        let mut tab = restore_scripts(dir.path(), &[(Some(&path), Some("SELECT 2;"))]).remove(0);
        assert!(tab.is_dirty());
        tab.mark_saved(tab.editor.buffer.revision(), tab.editor.buffer.text());
        assert!(!tab.is_dirty());
    }

    #[test]
    fn undo_over_a_readable_script_returns_to_the_disk_text() {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut tab) = restore_one_script(dir.path(), b"SELECT 1;", Some("SELECT 2;"));
        tab.editor.undo();
        assert_eq!(tab.editor.buffer.text(), "SELECT 1;");
    }

    #[test]
    fn a_recovered_tab_not_saved_before_a_crash_keeps_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Script-1-recovered.sql");
        let session = WorkspaceSession {
            tabs: vec![PersistedTab::Script {
                connection_id: Some("owner".into()),
                title: "Script-1-recovered".into(),
                script_path: Some(path.clone()),
                unsaved_text: Some("SELECT 2;".into()),
                editor_focused: true,
            }],
            ..Default::default()
        };
        save_workspace_session(dir.path(), &session).unwrap();
        let tab = restore_again(dir.path()).remove(&0).unwrap();
        assert_eq!(tab.script_path.as_ref(), Some(&path));
        assert_eq!(tab.title, "Script-1-recovered");
        assert_eq!(tab.editor.buffer.text(), "SELECT 2;");
        save_dirty_tab(&tab);
        assert_eq!(std::fs::read(&path).unwrap(), b"SELECT 2;");
    }

    #[test]
    fn a_crash_after_autosave_keeps_the_text_typed_into_a_recovered_tab() {
        for repaired in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (path, mut tab) = restore_one_script(dir.path(), NOT_UTF8, Some("SELECT 2;"));
            type_into(&mut tab, " -- more");
            let text = tab.editor.buffer.text();
            assert_ne!(text, "SELECT 2;");
            // Autosave writes the file but not the session; then the app crashes
            save_dirty_tab(&tab);
            let original = if repaired { b"SELECT 1;" } else { NOT_UTF8 };
            std::fs::write(&path, original).unwrap();

            let tab = restore_again(dir.path()).remove(&0).unwrap();
            assert_eq!(tab.editor.buffer.text(), text);
            assert!(!tab.is_dirty());
            assert_eq!(tab.current_result.last_error, None);
            let recovered = dir.path().join("Script-1-recovered.sql");
            assert_eq!(tab.script_path.as_ref(), Some(&recovered));
            save_dirty_tab(&tab);
            assert_eq!(std::fs::read_to_string(&recovered).unwrap(), text);
            assert_eq!(std::fs::read(&path).unwrap(), original);
            assert!(!dir.path().join("Script-1-recovered-2.sql").exists());
        }
    }

    #[test]
    fn a_recovery_replaces_only_its_own_entry_in_the_stored_session() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Script-1.sql");
        std::fs::write(&path, NOT_UTF8).unwrap();
        let script =
            |title: &str, path: PathBuf, unsaved_text: Option<&str>| PersistedTab::Script {
                connection_id: Some("owner".into()),
                title: title.into(),
                script_path: Some(path),
                unsaved_text: unsaved_text.map(Into::into),
                editor_focused: false,
            };
        let mut session = WorkspaceSession {
            active_tab: 2,
            navigator_width: 300.0,
            tabs: vec![
                PersistedTab::Table {
                    connection_id: Some("not loaded".into()),
                    schema: "public".into(),
                    table: "orders".into(),
                    filter_sql: "id = 1".into(),
                    active_subtab: TableSubTab::Data,
                    active_property_section: PropertySection::Columns,
                    fetch_size: 150,
                },
                script("Script-1", path, Some("SELECT 2;")),
                script("Gone", dir.path().join("Gone.sql"), Some("SELECT 3;")),
            ],
            ..Default::default()
        };
        save_workspace_session(dir.path(), &session).unwrap();
        restore_again(dir.path());
        session.tabs[1] = script(
            "Script-1-recovered",
            dir.path().join("Script-1-recovered.sql"),
            None,
        );
        assert_eq!(
            serde_json::to_value(load_workspace_session(dir.path()).unwrap()).unwrap(),
            serde_json::to_value(&session).unwrap()
        );
    }

    #[test]
    fn the_stored_session_is_not_rewritten_without_a_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let [readable, locked, missing] =
            ["Readable.sql", "Locked.sql", "Missing.sql"].map(|name| dir.path().join(name));
        std::fs::write(&readable, "SELECT 1;").unwrap();
        std::fs::write(&locked, NOT_UTF8).unwrap();
        let session = WorkspaceSession {
            tabs: [
                (&readable, Some("SELECT 2;")),
                (&locked, None),
                (&missing, Some("SELECT 3;")),
            ]
            .map(|(path, unsaved_text)| PersistedTab::Script {
                connection_id: None,
                title: "Script".into(),
                script_path: Some(path.clone()),
                unsaved_text: unsaved_text.map(Into::into),
                editor_focused: true,
            })
            .into(),
            ..Default::default()
        };
        // Compact JSON: any rewrite would store it pretty-printed
        let stored = serde_json::to_vec(&session).unwrap();
        let file = workspace_session_path(dir.path());
        std::fs::write(&file, &stored).unwrap();
        assert_eq!(restore_again(dir.path()).len(), 3);
        assert_eq!(std::fs::read(&file).unwrap(), stored);
    }

    #[test]
    fn a_recovered_copy_that_cannot_be_written_stays_an_unsaved_draft() {
        let dir = tempfile::tempdir().unwrap();
        // `atomic_write` cannot create its temporary file over this directory
        std::fs::create_dir(dir.path().join("Script-1-recovered.fastdb-tmp")).unwrap();
        let (path, tab) = restore_one_script(dir.path(), NOT_UTF8, Some("SELECT 2;"));
        let recovered = dir.path().join("Script-1-recovered.sql");
        assert_eq!(tab.script_path.as_ref(), Some(&recovered));
        let error = tab.current_result.last_error.clone().unwrap();
        assert!(
            error.starts_with(&format!("Cannot read {}: ", path.display())),
            "{error}"
        );
        assert!(
            error.contains(&format!("Cannot save {}: ", recovered.display())),
            "{error}"
        );
        assert!(!recovered.exists());
        assert_draft_survives_undo(tab, false);
        assert_eq!(std::fs::read(&path).unwrap(), NOT_UTF8);

        // The session holds the draft under its new path, so the next launch keeps it too
        let tab = restore_again(dir.path()).remove(&0).unwrap();
        assert_eq!(tab.title, "Script-1-recovered");
        assert_eq!(tab.script_path.as_ref(), Some(&recovered));
        assert_eq!(tab.editor.buffer.text(), "SELECT 2;");
        assert!(tab.is_dirty());
    }
}
