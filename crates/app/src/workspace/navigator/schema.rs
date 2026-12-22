use super::*;
impl Workspace {
    pub(super) fn visible_navigator_relations(&self) -> Vec<(String, String)> {
        let filtering = self.navigator_relation_filter_active();
        visible_relations(
            self.connections.navigator(),
            &self.connections.active().schema_tree,
            self.navigator_is_flat(),
            filtering,
            |schema, name| self.navigator_relation_matches(schema, name),
        )
    }

    pub(super) fn append_schema_node(
        &self,
        mut nav_tree: Stateful<Div>,
        conn_id: &str,
        schema_name: &String,
        s_tables: &[TableSummary],
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;

        let filtering = self.navigator_relation_filter_active();
        let is_schema_exp = filtering
            || self
                .connections
                .navigator()
                .nav_schema_expanded
                .contains(schema_name);
        let s_name_clone = schema_name.clone();
        let schema_id = format!("nav-schema-{}", schema_name);

        // Level 4: Schema item (e.g. public)
        nav_tree = nav_tree.child(
            div()
                .id(ElementId::Name(schema_id.into()))
                .flex()
                .items_center()
                .h(px(22.0))
                .pl(px(50.0))
                .rounded_sm()
                .hover(|s| s.bg(theme.bg_surface_hover))
                .on_mouse_down(
                    MouseButton::Right,
                    Self::nav_context_menu_listener(
                        NavContextTarget::Schema {
                            conn_id: conn_id.to_owned(),
                            schema: schema_name.clone(),
                        },
                        cx,
                    ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_size(px(11.5))
                        .child(nav_chevron(
                            format!("nav-chev-schema-{}", schema_name),
                            if is_schema_exp { "▾" } else { "▸" },
                            12.0,
                            10.0,
                            theme.text_muted,
                            theme.text_primary,
                            cx,
                            move |this, _| {
                                toggle_key(
                                    &mut this.connections.navigator_mut().nav_schema_expanded,
                                    &s_name_clone,
                                )
                            },
                        ))
                        .child(img("icons/schema.svg").w(px(16.0)).h(px(16.0)))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(schema_name.clone()),
                        ),
                ),
        );

        if is_schema_exp {
            return self.append_relation_folders(nav_tree, schema_name, s_tables, cx);
        }

        nav_tree
    }

    /// The relation folders of a schema and, when open, the relations in them
    pub(super) fn append_relation_folders(
        &self,
        mut nav_tree: Stateful<Div>,
        schema_name: &str,
        s_tables: &[TableSummary],
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let filtering = self.navigator_relation_filter_active();
        let flat = self.navigator_is_flat();
        for group in RelationGroup::shown(flat).iter().copied() {
            let key = group.expansion_key(schema_name);
            let expanded = (filtering
                && s_tables.iter().any(|table| {
                    RelationGroup::from_type(&table.table_type) == group
                        && self.navigator_relation_matches(schema_name, &table.name)
                }))
                || (!filtering
                    && self
                        .connections
                        .navigator()
                        .nav_tables_expanded
                        .contains(&key));
            let toggle = key.clone();
            let conn_id = self
                .connections
                .active_connection_id
                .clone()
                .unwrap_or_default();
            let schema_for_menu = schema_name.to_string();
            let is_views = group == RelationGroup::Views;

            let mut folder_row = div()
                .id(ElementId::Name(format!("nav-relations-{key}").into()))
                .flex()
                .items_center()
                .h(px(22.0))
                .pl(tree_indent(62.0, flat))
                .rounded_sm()
                .hover(|s| s.bg(theme.bg_surface_hover));

            if !conn_id.is_empty()
                && (group == RelationGroup::Tables || group == RelationGroup::Views)
            {
                let schema = schema_for_menu.clone();
                let conn_id_clone = conn_id.clone();
                folder_row = folder_row.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.open_nav_target_context_menu(
                            NavContextTarget::Folder {
                                conn_id: conn_id_clone.clone(),
                                schema: schema.clone(),
                                is_views,
                            },
                            event.position,
                        );
                        cx.notify();
                    }),
                );
            }

            nav_tree = nav_tree.child(
                folder_row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_size(px(11.5))
                        .child(nav_chevron(
                            format!("nav-chev-relations-{key}"),
                            if expanded { "▾" } else { "▸" },
                            12.0,
                            10.0,
                            theme.text_muted,
                            theme.text_primary,
                            cx,
                            move |this, _| {
                                toggle_key(
                                    &mut this.connections.navigator_mut().nav_tables_expanded,
                                    &toggle,
                                )
                            },
                        ))
                        .child(img("icons/folder_table.svg").w(px(16.0)).h(px(16.0)))
                        .child(group.label()),
                ),
            );
            if expanded {
                if filtering {
                    nav_tree = nav_tree.child(
                        div()
                            .pl(tree_indent(78.0, flat))
                            .text_color(theme.text_muted)
                            .child("Filtered by search"),
                    );
                }
                let mut found = false;
                for table in s_tables
                    .iter()
                    .filter(|t| RelationGroup::from_type(&t.table_type) == group)
                    .filter(|t| self.navigator_relation_matches(schema_name, &t.name))
                {
                    found = true;
                    nav_tree = self.append_table_node(nav_tree, table, cx);
                }
                if !found {
                    nav_tree = nav_tree.child(
                        div()
                            .pl(tree_indent(78.0, flat))
                            .py_1()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child("No loaded objects in this category"),
                    );
                }
            }
        }

        nav_tree
    }
}

fn visible_relations(
    state: &super::connection_state::NavigatorState,
    schemas: &std::collections::BTreeMap<String, Vec<TableSummary>>,
    flat: bool,
    filtering: bool,
    matches: impl Fn(&str, &str) -> bool,
) -> Vec<(String, String)> {
    let mut visible = Vec::new();
    for (schema, tables) in schemas {
        if !flat && !filtering && !state.nav_schema_expanded.contains(schema) {
            continue;
        }
        for group in RelationGroup::shown(flat).iter().copied() {
            if !filtering
                && !state
                    .nav_tables_expanded
                    .contains(&group.expansion_key(schema))
            {
                continue;
            }
            visible.extend(
                tables
                    .iter()
                    .filter(|table| RelationGroup::from_type(&table.table_type) == group)
                    .filter(|table| matches(schema, &table.name))
                    .map(|table| (schema.clone(), table.name.clone())),
            );
        }
    }
    visible
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::workspace) enum RelationGroup {
    Tables,
    Views,
    MaterializedViews,
    Other,
}
pub(super) fn table_folder_key(schema: &str) -> String {
    RelationGroup::Tables.expansion_key(schema)
}
impl RelationGroup {
    const ALL: [Self; 4] = [
        Self::Tables,
        Self::Views,
        Self::MaterializedViews,
        Self::Other,
    ];
    /// Folders of a schema; SQLite has neither materialized views nor other relation kinds
    pub(super) fn shown(flat: bool) -> &'static [Self] {
        if flat {
            &[Self::Tables, Self::Views]
        } else {
            &Self::ALL
        }
    }
    pub(in crate::workspace) fn from_type(value: &str) -> Self {
        match value.trim().to_ascii_uppercase().as_str() {
            "BASE TABLE" | "TABLE" | "PARTITIONED TABLE" | "FOREIGN TABLE" => Self::Tables,
            "VIEW" => Self::Views,
            "MATERIALIZED VIEW" => Self::MaterializedViews,
            _ => Self::Other,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Tables => "Tables",
            Self::Views => "Views",
            Self::MaterializedViews => "Materialized Views",
            Self::Other => "Other Relations",
        }
    }
    pub(in crate::workspace) fn expansion_key(self, schema: &str) -> String {
        format!("{}:{}:{}", schema.len(), schema, self.label())
    }
}

#[cfg(test)]
mod tests {
    use super::RelationGroup;
    #[test]
    fn visible_ranges_follow_tree_order_expansion_and_search() {
        use crate::workspace::connection_state::NavigatorState;
        use db_wire::TableSummary;
        let table = |schema: &str, name: &str, kind: &str| TableSummary {
            schema: schema.into(),
            name: name.into(),
            table_type: kind.into(),
            estimated_rows: None,
        };
        let schemas = [
            (
                "public".into(),
                vec![
                    table("public", "view", "VIEW"),
                    table("public", "a", "TABLE"),
                    table("public", "b", "TABLE"),
                ],
            ),
            ("sales".into(), vec![table("sales", "c", "TABLE")]),
        ]
        .into();
        let mut state = NavigatorState::default();
        let key = |schema: &str, name: &str| (schema.to_owned(), name.to_owned());
        assert_eq!(
            super::visible_relations(&state, &schemas, false, false, |_, _| true),
            vec![key("public", "a"), key("public", "b")]
        );
        state.nav_schema_expanded.insert("sales".into());
        state
            .nav_tables_expanded
            .insert(RelationGroup::Tables.expansion_key("sales"));
        state
            .nav_tables_expanded
            .insert(RelationGroup::Views.expansion_key("public"));
        assert_eq!(
            super::visible_relations(&state, &schemas, false, false, |_, _| true),
            vec![
                key("public", "a"),
                key("public", "b"),
                key("public", "view"),
                key("sales", "c")
            ]
        );
        state.nav_schema_expanded.clear();
        state.nav_tables_expanded.clear();
        assert!(super::visible_relations(&state, &schemas, false, false, |_, _| true).is_empty());
        assert_eq!(
            super::visible_relations(&state, &schemas, false, true, |_, name| name != "b"),
            vec![key("public", "a"), key("public", "view"), key("sales", "c")]
        );
        assert!(super::visible_relations(&state, &schemas, false, true, |_, _| false).is_empty());
    }

    #[test]
    fn relation_folders_preserve_native_kinds_and_independent_expansion() {
        use RelationGroup::*;
        for (kind, expected) in [
            ("BASE TABLE", Tables),
            ("table", Tables),
            ("PARTITIONED TABLE", Tables),
            ("VIEW", Views),
            (" materialized view ", MaterializedViews),
            ("provider extension", Other),
            ("", Other),
        ] {
            assert_eq!(RelationGroup::from_type(kind), expected);
        }
        let keys: std::collections::HashSet<_> = RelationGroup::ALL
            .into_iter()
            .map(|g| g.expansion_key("public"))
            .collect();
        assert_eq!(keys.len(), 4);
        let initial = crate::workspace::connection_state::NavigatorState::default();
        assert!(
            initial
                .nav_tables_expanded
                .contains(&Tables.expansion_key("public"))
        );
        assert!(
            !initial
                .nav_tables_expanded
                .contains(&Views.expansion_key("public"))
        );
        assert_ne!(
            Tables.expansion_key("6:public:Views"),
            Views.expansion_key("public")
        );
        assert_ne!(Views.expansion_key("a:b"), Views.expansion_key("a"));
    }

    #[test]
    fn a_flat_tree_ignores_schema_expansion_and_shows_tables_and_views() {
        use crate::workspace::connection_state::NavigatorState;
        use db_wire::{DbDriverKind, TableSummary};
        assert!(!DbDriverKind::Sqlite.has_schema_levels());
        for kind in [
            DbDriverKind::Postgres,
            DbDriverKind::MySql,
            DbDriverKind::MariaDb,
            DbDriverKind::SqlServer,
            DbDriverKind::Oracle,
            DbDriverKind::Db2,
        ] {
            assert!(kind.has_schema_levels(), "{kind:?}");
        }
        assert_eq!(
            RelationGroup::shown(true),
            [RelationGroup::Tables, RelationGroup::Views]
        );
        assert_eq!(RelationGroup::shown(false), RelationGroup::ALL);
        let table = |name: &str, kind: &str| TableSummary {
            schema: "main".into(),
            name: name.into(),
            table_type: kind.into(),
            estimated_rows: None,
        };
        let schemas = [(
            "main".to_string(),
            vec![table("v", "view"), table("a", "table")],
        )]
        .into();
        let mut state = NavigatorState::default();
        state
            .nav_tables_expanded
            .insert(RelationGroup::Tables.expansion_key("main"));
        // "main" is not in nav_schema_expanded: a flat tree has no schema row to expand
        assert!(super::visible_relations(&state, &schemas, false, false, |_, _| true).is_empty());
        assert_eq!(
            super::visible_relations(&state, &schemas, true, false, |_, _| true),
            [("main".to_string(), "a".to_string())]
        );
        state
            .nav_tables_expanded
            .insert(RelationGroup::Views.expansion_key("main"));
        assert_eq!(
            super::visible_relations(&state, &schemas, true, false, |_, _| true),
            [
                ("main".to_string(), "a".to_string()),
                ("main".to_string(), "v".to_string())
            ]
        );
    }

    #[test]
    fn a_flat_tree_starts_right_under_the_connection() {
        use crate::workspace::navigator::tree_indent;
        use gpui::px;
        assert_eq!(tree_indent(62.0, false), px(62.0));
        // The Tables folder takes the place of the Databases folder
        assert_eq!(tree_indent(62.0, true), px(14.0));
        assert_eq!(tree_indent(74.0, true), px(26.0));
    }
}
