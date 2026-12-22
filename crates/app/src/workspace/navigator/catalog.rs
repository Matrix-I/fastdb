//! Catalog folders under a table (Dependencies … Policies): the same data as Properties,
//! loaded when a folder is opened and kept until the connection's metadata is refreshed.
use super::super::catalog_panel::{CatalogState, fetch_catalog_section};
#[cfg(test)]
use super::super::metadata_state::MetadataState;
use super::*;
use crate::workspace::connection_state::NavigatorState;
use db_wire::catalog::CatalogSection;
use db_wire::metadata::{MetadataCapabilities, MetadataFeature, MetadataSupport};

/// Names listed in one folder; Properties shows the full list
const MAX_FOLDER_ROWS: usize = 200;

/// Schema, relation and section of one folder
pub(super) type CatalogKey = (String, String, CatalogSection);

pub(super) struct CatalogFolder {
    pub section: CatalogSection,
    /// Last part of the folder's expansion key
    pub id: &'static str,
    /// Shown when the section loaded without rows
    pub empty: &'static str,
}

pub(super) const FOLDERS: [CatalogFolder; 6] = [
    CatalogFolder {
        section: CatalogSection::Dependencies,
        id: "dependencies",
        empty: "(No dependencies)",
    },
    CatalogFolder {
        section: CatalogSection::References,
        id: "references",
        empty: "(No references)",
    },
    CatalogFolder {
        section: CatalogSection::Partitions,
        id: "partitions",
        empty: "(No partitions)",
    },
    CatalogFolder {
        section: CatalogSection::Triggers,
        id: "triggers",
        empty: "(No triggers)",
    },
    CatalogFolder {
        section: CatalogSection::Rules,
        id: "rules",
        empty: "(No rules)",
    },
    CatalogFolder {
        section: CatalogSection::Policies,
        id: "policies",
        empty: "(No policies)",
    },
];

/// Loaded folders of one connection, valid for one metadata generation
#[derive(Default)]
pub(in crate::workspace) struct NavCatalog {
    generation: Option<u64>,
    sections: HashMap<CatalogKey, CatalogState>,
}

impl NavCatalog {
    fn is_current(&self, generation: u64) -> bool {
        self.generation == Some(generation)
    }

    fn advance(&mut self, generation: u64) {
        if !self.is_current(generation) {
            self.generation = Some(generation);
            self.sections.clear();
        }
    }

    pub(super) fn state(&self, key: &CatalogKey) -> Option<&CatalogState> {
        self.sections.get(key)
    }

    /// Lets the next opening of a folder load it again
    pub(super) fn forget_failed(&mut self, key: &CatalogKey) {
        if matches!(self.sections.get(key), Some(CatalogState::Failed(_))) {
            self.sections.remove(key);
        }
    }
}

/// Folders on screen that have no data yet
fn missing_sections(
    nav: &NavigatorState,
    tables: &[TableSummary],
    catalog: &NavCatalog,
    capabilities: MetadataCapabilities,
) -> Vec<CatalogKey> {
    if nav.nav_table_expanded.is_empty() {
        return Vec::new();
    }
    let mut missing = Vec::new();
    for table in tables {
        let table_key = format!("{}.{}", table.schema, table.name);
        if !nav.nav_table_expanded.contains(&table_key) {
            continue;
        }
        for folder in &FOLDERS {
            let key = (table.schema.clone(), table.name.clone(), folder.section);
            if capabilities.support(MetadataFeature::Catalog(folder.section))
                == MetadataSupport::Available
                && nav
                    .nav_subfolder_expanded
                    .contains(&format!("{table_key}.{}", folder.id))
                && !catalog.sections.contains_key(&key)
            {
                missing.push(key);
            }
        }
    }
    missing
}

/// Lines to show under a folder, or `None` when the provider has no such objects. A closed folder
/// has none, so rendering it does not copy its names.
pub(super) fn folder_lines(
    state: Option<&CatalogState>,
    support: MetadataSupport,
    empty: &str,
    is_open: bool,
) -> Option<Vec<String>> {
    if support == MetadataSupport::Unsupported {
        return None;
    }
    if !is_open {
        return Some(Vec::new());
    }
    let explain = |support: MetadataSupport| {
        vec![
            support
                .explanation()
                .unwrap_or("Metadata unavailable")
                .to_string(),
        ]
    };
    if support == MetadataSupport::NotImplemented {
        return Some(explain(support));
    }
    Some(match state {
        None | Some(CatalogState::Loading) => vec!["Loading…".into()],
        Some(CatalogState::Unavailable(support)) => explain(*support),
        Some(CatalogState::Failed(error)) => {
            let message = error.message().unwrap_or_default();
            vec![
                message
                    .lines()
                    .next()
                    .unwrap_or("Metadata unavailable")
                    .to_string(),
            ]
        }
        Some(CatalogState::Ready(rows)) if rows.is_empty() => vec![empty.to_string()],
        Some(CatalogState::Ready(rows)) => {
            let mut lines: Vec<_> = rows
                .iter()
                .take(MAX_FOLDER_ROWS)
                .map(|row| row.name.clone())
                .collect();
            if rows.len() > MAX_FOLDER_ROWS {
                lines.push(format!(
                    "… {} more in Properties",
                    rows.len() - MAX_FOLDER_ROWS
                ));
            }
            lines
        }
    })
}

impl Workspace {
    /// Whether open folders must be loaded again because the metadata was refreshed
    pub(super) fn navigator_catalog_is_stale(&self) -> bool {
        let session = self.connections.active();
        session.driver.is_some() && !session.nav_catalog.is_current(session.metadata_generation)
    }

    /// Loads the open catalog folders that have no data yet, one after the other
    pub(super) fn load_expanded_catalog_folders(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = self.connections.active_connection_id.clone() else {
            return;
        };
        let Some(driver) = self.connections.active().driver.clone() else {
            return;
        };
        let generation = self.connections.active().metadata_generation;
        self.connections
            .session_mut(&owner)
            .nav_catalog
            .advance(generation);
        let session = self.connections.active();
        let missing = missing_sections(
            self.connections.navigator(),
            &session.tables,
            &session.nav_catalog,
            driver.metadata_capabilities(),
        );
        if missing.is_empty() {
            return;
        }
        let catalog = &mut self.connections.session_mut(&owner).nav_catalog;
        for key in &missing {
            catalog.sections.insert(key.clone(), CatalogState::Loading);
        }
        cx.spawn(async move |this, cx| {
            for key in missing {
                let state =
                    fetch_catalog_section(driver.clone(), key.0.clone(), key.1.clone(), key.2)
                        .await;
                let current = this.update(cx, |this, cx| {
                    let session = this.connections.session_mut(&owner);
                    if !session.nav_catalog.is_current(generation)
                        || session.metadata_generation != generation
                        || !session
                            .driver
                            .as_ref()
                            .is_some_and(|current| Arc::ptr_eq(current, &driver))
                    {
                        return false;
                    }
                    session.nav_catalog.sections.insert(key, state);
                    cx.notify();
                    true
                });
                if !matches!(current, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // `super::*` brings in `gpui::test`, which would shadow the built-in attribute
    use core::prelude::v1::test;
    use db_wire::catalog::CatalogRow;
    use db_wire::metadata::MetadataCapabilities;

    const CAPABILITIES: MetadataCapabilities = MetadataCapabilities::new(
        &[
            MetadataFeature::Catalog(CatalogSection::Triggers),
            MetadataFeature::Catalog(CatalogSection::References),
        ],
        &[MetadataFeature::Catalog(CatalogSection::Rules)],
    );

    fn table(name: &str) -> TableSummary {
        TableSummary {
            schema: "main".into(),
            name: name.into(),
            table_type: "table".into(),
            estimated_rows: None,
        }
    }

    fn key(name: &str, section: CatalogSection) -> CatalogKey {
        ("main".into(), name.into(), section)
    }

    fn row(name: String) -> CatalogRow {
        CatalogRow {
            name,
            kind: "Trigger".into(),
            definition: String::new(),
            relation: None,
        }
    }

    #[test]
    fn only_open_supported_folders_without_data_are_loaded() {
        let tables = [table("orders"), table("customers")];
        let mut nav = NavigatorState::default();
        let mut catalog = NavCatalog::default();
        nav.nav_subfolder_expanded
            .insert("main.orders.triggers".into());
        nav.nav_subfolder_expanded
            .insert("main.orders.rules".into());
        nav.nav_subfolder_expanded
            .insert("main.orders.policies".into());
        nav.nav_subfolder_expanded
            .insert("main.customers.references".into());
        // Folders of a closed table are not on screen
        assert!(missing_sections(&nav, &tables, &catalog, CAPABILITIES).is_empty());
        nav.nav_table_expanded.insert("main.orders".into());
        assert_eq!(
            missing_sections(&nav, &tables, &catalog, CAPABILITIES),
            [key("orders", CatalogSection::Triggers)]
        );
        nav.nav_table_expanded.insert("main.customers".into());
        catalog.sections.insert(
            key("orders", CatalogSection::Triggers),
            CatalogState::Loading,
        );
        assert_eq!(
            missing_sections(&nav, &tables, &catalog, CAPABILITIES),
            [key("customers", CatalogSection::References)]
        );
    }

    #[test]
    fn refreshed_metadata_drops_loaded_folders() {
        let mut catalog = NavCatalog::default();
        assert!(!catalog.is_current(0));
        catalog.advance(0);
        catalog.sections.insert(
            key("orders", CatalogSection::Triggers),
            CatalogState::Loading,
        );
        catalog.advance(0);
        assert_eq!(catalog.sections.len(), 1);
        catalog.advance(1);
        assert!(catalog.is_current(1));
        assert!(catalog.sections.is_empty());
    }

    #[test]
    fn only_a_failed_folder_is_forgotten_for_a_retry() {
        let mut catalog = NavCatalog::default();
        let failed = key("orders", CatalogSection::Triggers);
        let ready = key("orders", CatalogSection::References);
        catalog.sections.insert(
            failed.clone(),
            CatalogState::Failed(MetadataState::Failed("locked".into())),
        );
        catalog
            .sections
            .insert(ready.clone(), CatalogState::Ready(Arc::new(Vec::new())));
        catalog.forget_failed(&failed);
        catalog.forget_failed(&ready);
        assert!(!catalog.sections.contains_key(&failed));
        assert!(catalog.sections.contains_key(&ready));
    }

    #[test]
    fn unsupported_folders_are_hidden_and_others_say_what_is_known() {
        use MetadataSupport::*;
        let lines =
            |state: Option<&CatalogState>, support| folder_lines(state, support, "(none)", true);
        assert_eq!(lines(None, Unsupported), None);
        assert_eq!(
            lines(None, NotImplemented),
            Some(vec![NotImplemented.explanation().unwrap().to_string()])
        );
        assert_eq!(lines(None, Available), Some(vec!["Loading…".into()]));
        assert_eq!(
            lines(Some(&CatalogState::Loading), Available),
            Some(vec!["Loading…".into()])
        );
        let ready = |count: usize| {
            CatalogState::Ready(Arc::new((0..count).map(|i| row(format!("t{i}"))).collect()))
        };
        assert_eq!(
            lines(Some(&ready(0)), Available),
            Some(vec!["(none)".into()])
        );
        assert_eq!(
            lines(Some(&ready(2)), Available),
            Some(vec!["t0".into(), "t1".into()])
        );
        let many = lines(Some(&ready(MAX_FOLDER_ROWS + 3)), Available).unwrap();
        assert_eq!(many.len(), MAX_FOLDER_ROWS + 1);
        assert_eq!(many.last().unwrap(), "… 3 more in Properties");
        assert_eq!(
            lines(
                Some(&CatalogState::Failed(MetadataState::Failed(
                    "database is locked\ndetail".into()
                ))),
                Available
            ),
            Some(vec!["Metadata load failed. database is locked".into()])
        );
    }

    #[test]
    fn a_closed_folder_is_shown_without_building_its_lines() {
        use MetadataSupport::*;
        let ready = CatalogState::Ready(Arc::new(vec![row("audit".into())]));
        let closed = |support| folder_lines(Some(&ready), support, "(none)", false);
        assert_eq!(closed(Available), Some(Vec::new()));
        assert_eq!(closed(NotImplemented), Some(Vec::new()));
        assert_eq!(closed(Unsupported), None);
    }
}
