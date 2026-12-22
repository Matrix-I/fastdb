use super::*;
use db_wire::catalog::CatalogSection;
use db_wire::metadata::MetadataFeature;
impl Workspace {
    pub(super) fn append_table_details(
        &self,
        mut nav_tree: Stateful<Div>,
        table_schema: String,
        table_name: String,
        table_key: String,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let flat = self.navigator_is_flat();

        // 1. Columns
        let col_key = format!("{}.columns", table_key);
        let is_col_exp = self
            .connections
            .navigator()
            .nav_subfolder_expanded
            .contains(&col_key);
        let col_key_toggle = col_key.clone();
        let cols_for_table = self
            .connections
            .active()
            .table_columns
            .get(&(table_schema.clone(), table_name.clone()));

        nav_tree = nav_tree.child(
            div()
                .id(ElementId::Name(
                    format!("nav-cat-cols-{}-{}", table_schema, table_name).into(),
                ))
                .flex()
                .items_center()
                .h(px(22.0))
                .pl(tree_indent(86.0, flat))
                .pr_2()
                .rounded_sm()
                .hover(|s| s.bg(theme.bg_surface_hover))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_size(px(11.5))
                        .child(nav_chevron(
                            format!("nav-chev-{}", col_key_toggle),
                            if is_col_exp { "▾" } else { "▸" },
                            10.0,
                            9.0,
                            theme.text_muted,
                            theme.text_primary,
                            cx,
                            move |this, _| {
                                toggle_key(
                                    &mut this.connections.navigator_mut().nav_subfolder_expanded,
                                    &col_key_toggle,
                                )
                            },
                        ))
                        .child(img("icons/columns.svg").w(px(16.0)).h(px(16.0)))
                        .child(div().text_color(theme.text_primary).child("Columns")),
                ),
        );

        if is_col_exp {
            if let Some(cols) = cols_for_table {
                if cols.is_empty() {
                    nav_tree = nav_tree.child(
                        div()
                            .h(px(20.0))
                            .pl(tree_indent(98.0, flat))
                            .flex()
                            .items_center()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child("(No columns)"),
                    );
                } else {
                    for c in cols {
                        let col_name = c.name.clone();
                        let pick = self.column_open_pick(
                            self.connections
                                .active_connection_id
                                .clone()
                                .unwrap_or_default(),
                            table_schema.clone(),
                            table_name.clone(),
                            cx,
                        );
                        let picked_name = col_name.clone();
                        let is_pk = c.is_primary_key;
                        let type_str = c.data_type.display_name().to_lowercase();
                        let is_nullable = c.nullable;

                        let active_conn_id = self
                            .connections
                            .active_connection_id
                            .clone()
                            .unwrap_or_default();
                        let col_name_for_menu = col_name.clone();
                        let schema_for_col = table_schema.clone();
                        let table_for_col = table_name.clone();

                        nav_tree = nav_tree.child(
                            div()
                                .id(ElementId::Name(
                                    format!("nav-col-{}-{}-{}", table_schema, table_name, col_name)
                                        .into(),
                                ))
                                .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                                    pick(picked_name.clone(), event.click_count, window, cx);
                                    cx.stop_propagation();
                                })
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.open_nav_target_context_menu(
                                            NavContextTarget::Column {
                                                conn_id: active_conn_id.clone(),
                                                schema: schema_for_col.clone(),
                                                table: table_for_col.clone(),
                                                column: col_name_for_menu.clone(),
                                            },
                                            event.position,
                                        );
                                        cx.notify();
                                    }),
                                )
                                .flex()
                                .items_center()
                                .justify_between()
                                .h(px(20.0))
                                .pl(tree_indent(98.0, flat))
                                .pr_2()
                                .rounded_sm()
                                .hover(|s| s.bg(theme.bg_surface_hover))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .text_size(px(11.0))
                                        .child(if is_pk {
                                            img("icons/key.svg")
                                                .w(px(16.0))
                                                .h(px(16.0))
                                                .into_any_element()
                                        } else {
                                            img("icons/column.svg")
                                                .w(px(16.0))
                                                .h(px(16.0))
                                                .into_any_element()
                                        })
                                        .child(
                                            div()
                                                .font_weight(if is_pk {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(if is_pk {
                                                    theme.text_accent
                                                } else {
                                                    theme.text_primary
                                                })
                                                .child(col_name),
                                        )
                                        .child(
                                            div()
                                                .text_color(theme.text_muted)
                                                .child(format!(": {}", type_str)),
                                        ),
                                )
                                .child(if !is_nullable {
                                    div()
                                        .text_size(px(9.0))
                                        .text_color(theme.text_warning)
                                        .child("NOT NULL")
                                } else {
                                    div()
                                }),
                        );
                    }
                }
            } else {
                nav_tree = nav_tree.child(
                    div()
                        .h(px(20.0))
                        .pl(tree_indent(98.0, flat))
                        .flex()
                        .items_center()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child("(No columns)"),
                );
            }
        }

        // 2. Constraints
        let constr_key = format!("{}.constraints", table_key);
        let is_constr_exp = self
            .connections
            .navigator()
            .nav_subfolder_expanded
            .contains(&constr_key);
        let constr_key_toggle = constr_key.clone();
        let constraints_for_table = self
            .connections
            .active()
            .table_constraints
            .get(&(table_schema.clone(), table_name.clone()));

        nav_tree = nav_tree.child(
            div()
                .id(ElementId::Name(
                    format!("nav-cat-constr-{}-{}", table_schema, table_name).into(),
                ))
                .flex()
                .items_center()
                .h(px(22.0))
                .pl(tree_indent(86.0, flat))
                .pr_2()
                .rounded_sm()
                .hover(|s| s.bg(theme.bg_surface_hover))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_size(px(11.5))
                        .child(nav_chevron(
                            format!("nav-chev-{}", constr_key_toggle),
                            if is_constr_exp { "▾" } else { "▸" },
                            10.0,
                            9.0,
                            theme.text_muted,
                            theme.text_primary,
                            cx,
                            move |this, _| {
                                toggle_key(
                                    &mut this.connections.navigator_mut().nav_subfolder_expanded,
                                    &constr_key_toggle,
                                )
                            },
                        ))
                        .child(img("icons/folder_constraint.svg").w(px(16.0)).h(px(16.0)))
                        .child(div().text_color(theme.text_primary).child("Constraints")),
                ),
        );

        if is_constr_exp {
            let mut rendered_any = false;
            if let Some(constrs) = constraints_for_table {
                for (cname, ctype) in constrs {
                    rendered_any = true;
                    let active_conn_id = self
                        .connections
                        .active_connection_id
                        .clone()
                        .unwrap_or_default();
                    let constr_name = cname.clone();
                    let constr_type = Some(ctype.clone());
                    let schema_for_constr = table_schema.clone();
                    let table_for_constr = table_name.clone();
                    nav_tree = nav_tree.child(
                        div()
                            .id(ElementId::Name(
                                format!("nav-constr-{}-{}-{}", table_schema, table_name, cname)
                                    .into(),
                            ))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.open_nav_target_context_menu(
                                        NavContextTarget::Constraint {
                                            conn_id: active_conn_id.clone(),
                                            schema: schema_for_constr.clone(),
                                            table: table_for_constr.clone(),
                                            constraint: constr_name.clone(),
                                            constraint_type: constr_type.clone(),
                                        },
                                        event.position,
                                    );
                                    cx.notify();
                                }),
                            )
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .h(px(20.0))
                            .pl(tree_indent(98.0, flat))
                            .text_size(px(11.0))
                            .child(img("icons/constraint.svg").w(px(16.0)).h(px(16.0)))
                            .child(div().text_color(theme.text_primary).child(cname.clone()))
                            .child(
                                div()
                                    .text_color(theme.text_muted)
                                    .child(format!("({})", ctype)),
                            ),
                    );
                }
            }
            if !rendered_any {
                nav_tree = nav_tree.child(
                    div()
                        .h(px(20.0))
                        .pl(tree_indent(98.0, flat))
                        .flex()
                        .items_center()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child("(No constraints)"),
                );
            }
        }

        // 3. Foreign Keys
        let fk_key = format!("{}.foreign_keys", table_key);
        let is_fk_exp = self
            .connections
            .navigator()
            .nav_subfolder_expanded
            .contains(&fk_key);
        let fk_key_toggle = fk_key.clone();
        let fks_for_table: Vec<(String, String)> = constraints_for_table
            .map(|v| {
                v.iter()
                    .filter(|(_, ctype)| ctype.to_uppercase().contains("FOREIGN"))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();

        nav_tree = nav_tree.child(
            div()
                .id(ElementId::Name(
                    format!("nav-cat-fk-{}-{}", table_schema, table_name).into(),
                ))
                .flex()
                .items_center()
                .h(px(22.0))
                .pl(tree_indent(86.0, flat))
                .pr_2()
                .rounded_sm()
                .hover(|s| s.bg(theme.bg_surface_hover))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_size(px(11.5))
                        .child(nav_chevron(
                            format!("nav-chev-{}", fk_key_toggle),
                            if is_fk_exp { "▾" } else { "▸" },
                            10.0,
                            9.0,
                            theme.text_muted,
                            theme.text_primary,
                            cx,
                            move |this, _| {
                                toggle_key(
                                    &mut this.connections.navigator_mut().nav_subfolder_expanded,
                                    &fk_key_toggle,
                                )
                            },
                        ))
                        .child(img("icons/folder.svg").w(px(16.0)).h(px(16.0)))
                        .child(div().text_color(theme.text_primary).child("Foreign Keys")),
                ),
        );

        if is_fk_exp {
            if fks_for_table.is_empty() {
                nav_tree = nav_tree.child(
                    div()
                        .h(px(20.0))
                        .pl(tree_indent(98.0, flat))
                        .flex()
                        .items_center()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child("(No foreign keys)"),
                );
            } else {
                for (fk_name, _) in &fks_for_table {
                    nav_tree = nav_tree.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .h(px(20.0))
                            .pl(tree_indent(98.0, flat))
                            .text_size(px(11.0))
                            .child(img("icons/foreign_key.svg").w(px(16.0)).h(px(16.0)))
                            .child(div().text_color(theme.text_primary).child(fk_name.clone())),
                    );
                }
            }
        }

        // 4. Indexes
        let idx_key = format!("{}.indexes", table_key);
        let is_idx_exp = self
            .connections
            .navigator()
            .nav_subfolder_expanded
            .contains(&idx_key);
        let idx_key_toggle = idx_key.clone();
        let idxs_for_table = self
            .connections
            .active()
            .table_indexes
            .get(&(table_schema.clone(), table_name.clone()));

        nav_tree = nav_tree.child(
            div()
                .id(ElementId::Name(
                    format!("nav-cat-idx-{}-{}", table_schema, table_name).into(),
                ))
                .flex()
                .items_center()
                .h(px(22.0))
                .pl(tree_indent(86.0, flat))
                .pr_2()
                .rounded_sm()
                .hover(|s| s.bg(theme.bg_surface_hover))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_size(px(11.5))
                        .child(nav_chevron(
                            format!("nav-chev-{}", idx_key_toggle),
                            if is_idx_exp { "▾" } else { "▸" },
                            10.0,
                            9.0,
                            theme.text_muted,
                            theme.text_primary,
                            cx,
                            move |this, _| {
                                toggle_key(
                                    &mut this.connections.navigator_mut().nav_subfolder_expanded,
                                    &idx_key_toggle,
                                )
                            },
                        ))
                        .child(img("icons/folder.svg").w(px(16.0)).h(px(16.0)))
                        .child(div().text_color(theme.text_primary).child("Indexes")),
                ),
        );

        if is_idx_exp {
            let mut rendered_any = false;
            if let Some(idxs) = idxs_for_table {
                for iname in idxs {
                    rendered_any = true;
                    let active_conn_id = self
                        .connections
                        .active_connection_id
                        .clone()
                        .unwrap_or_default();
                    let index_name = iname.clone();
                    let schema_for_idx = table_schema.clone();
                    let table_for_idx = table_name.clone();
                    nav_tree = nav_tree.child(
                        div()
                            .id(ElementId::Name(
                                format!("nav-idx-{}-{}-{}", table_schema, table_name, iname).into(),
                            ))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.open_nav_target_context_menu(
                                        NavContextTarget::Index {
                                            conn_id: active_conn_id.clone(),
                                            schema: schema_for_idx.clone(),
                                            table: table_for_idx.clone(),
                                            index: index_name.clone(),
                                        },
                                        event.position,
                                    );
                                    cx.notify();
                                }),
                            )
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .h(px(20.0))
                            .pl(tree_indent(98.0, flat))
                            .text_size(px(11.0))
                            .child(img("icons/table_index.svg").w(px(16.0)).h(px(16.0)))
                            .child(div().text_color(theme.text_primary).child(iname.clone())),
                    );
                }
            }
            if !rendered_any {
                nav_tree = nav_tree.child(
                    div()
                        .h(px(20.0))
                        .pl(tree_indent(98.0, flat))
                        .flex()
                        .items_center()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child("(No indexes)"),
                );
            }
        }

        // Remaining categories: Dependencies, References, Partitions, Triggers, Rules, Policies
        let session = self.connections.active();
        let capabilities = session
            .driver
            .as_ref()
            .map(|driver| driver.metadata_capabilities())
            .unwrap_or_default();

        for folder in &super::catalog::FOLDERS {
            let section = folder.section;
            let catalog_key = (table_schema.clone(), table_name.clone(), section);
            let f_id = folder.id;
            let cat_key = format!("{}.{}", table_key, f_id);
            let is_cat_exp = self
                .connections
                .navigator()
                .nav_subfolder_expanded
                .contains(&cat_key);
            let Some(lines) = super::catalog::folder_lines(
                session.nav_catalog.state(&catalog_key),
                capabilities.support(MetadataFeature::Catalog(section)),
                folder.empty,
                is_cat_exp,
            ) else {
                continue;
            };
            let is_partition = section == CatalogSection::Partitions;
            let cat_key_toggle = cat_key.clone();

            nav_tree = nav_tree.child(
                div()
                    .id(ElementId::Name(
                        format!("nav-cat-{}-{}-{}", f_id, table_schema, table_name).into(),
                    ))
                    .flex()
                    .items_center()
                    .h(px(22.0))
                    .pl(tree_indent(86.0, flat))
                    .pr_2()
                    .rounded_sm()
                    .hover(|s| s.bg(theme.bg_surface_hover))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(px(11.5))
                            .child(nav_chevron(
                                format!("nav-chev-{}", cat_key_toggle),
                                if is_cat_exp { "▾" } else { "▸" },
                                10.0,
                                9.0,
                                theme.text_muted,
                                theme.text_primary,
                                cx,
                                move |this, cx| {
                                    let owner = this.connections.active_connection_id.clone();
                                    if let Some(owner) = owner {
                                        this.connections
                                            .session_mut(&owner)
                                            .nav_catalog
                                            .forget_failed(&catalog_key);
                                    }
                                    toggle_key(
                                        &mut this
                                            .connections
                                            .navigator_mut()
                                            .nav_subfolder_expanded,
                                        &cat_key_toggle,
                                    );
                                    this.load_expanded_catalog_folders(cx);
                                },
                            ))
                            .child(if is_partition {
                                img("icons/folder_table.svg").w(px(16.0)).h(px(16.0))
                            } else {
                                img("icons/folder.svg").w(px(16.0)).h(px(16.0))
                            })
                            .child(div().text_color(theme.text_primary).child(section.label())),
                    ),
            );

            for line in lines {
                nav_tree = nav_tree.child(
                    div()
                        .h(px(20.0))
                        .pl(tree_indent(98.0, flat))
                        .flex()
                        .items_center()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .whitespace_nowrap()
                        .child(line),
                );
            }
        }

        nav_tree
    }
}
