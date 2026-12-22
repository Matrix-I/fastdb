use super::*;
impl Workspace {
    pub(super) fn append_table_node(
        &self,
        mut nav_tree: Stateful<Div>,
        t: &TableSummary,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let flat = self.navigator_is_flat();

        let table_schema = t.schema.clone();
        let table_name = t.name.clone();
        let table_key = format!("{}.{}", table_schema, table_name);
        let is_table_exp = self
            .connections
            .navigator()
            .nav_table_expanded
            .contains(&table_key);
        let is_selected = self
            .connections
            .navigator()
            .selected_relations
            .contains(&(table_schema.clone(), table_name.clone()));
        let item_id = format!("nav-table-{}-{}", table_schema, table_name);

        let t_schema_for_click = table_schema.clone();
        let t_name_for_click = table_name.clone();
        let connection_id = self.connections.active_connection_id.clone();
        let conn_id_for_menu = connection_id.clone().unwrap_or_default();
        let is_view = RelationGroup::from_type(&t.table_type) == RelationGroup::Views;
        let menu_schema = table_schema.clone();
        let menu_table = table_name.clone();

        let mut row_div = div()
            .id(ElementId::Name(item_id.into()))
            .flex()
            .items_center()
            .justify_between()
            .h(px(22.0))
            .pl(tree_indent(74.0, flat))
            .pr_2()
            .rounded_sm()
            .hover(|s| s.bg(theme.bg_surface_hover))
            .cursor_pointer()
            // Single click selects; double click opens the table's data.
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.click_count() >= 2 {
                    if let Some(connection_id) = &connection_id {
                        this.query_table(connection_id, &t_schema_for_click, &t_name_for_click, cx);
                    }
                } else {
                    let visible = if event.modifiers().shift {
                        this.visible_navigator_relations()
                    } else {
                        Vec::new()
                    };
                    this.connections.navigator_mut().select_relation_range(
                        (t_schema_for_click.clone(), t_name_for_click.clone()),
                        &visible,
                        event.modifiers().shift,
                    );
                    cx.notify();
                }
            }));

        if !conn_id_for_menu.is_empty() {
            let conn_id = conn_id_for_menu.clone();
            let schema = menu_schema.clone();
            let name = menu_table.clone();
            row_div = row_div.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let target = if is_view {
                        NavContextTarget::View {
                            conn_id: conn_id.clone(),
                            schema: schema.clone(),
                            view: name.clone(),
                        }
                    } else {
                        NavContextTarget::Table {
                            conn_id: conn_id.clone(),
                            schema: schema.clone(),
                            table: name.clone(),
                        }
                    };
                    this.open_nav_target_context_menu(target, event.position);
                    cx.notify();
                }),
            );
        }

        if self.connections.navigator().selected_relation.as_ref()
            == Some(&(table_schema.clone(), table_name.clone()))
        {
            row_div = row_div.anchor_scroll(Some(self.navigator_anchor.clone()));
        }
        if is_selected {
            row_div = row_div.bg(rgb(0x135ba2));
        }

        let t_key_for_chev = table_key.clone();
        nav_tree = nav_tree.child(
            row_div
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_size(px(11.5))
                        .child(nav_chevron(
                            format!("nav-chev-{}-{}", table_schema, table_name),
                            if is_table_exp { "▾" } else { "▸" },
                            12.0,
                            10.0,
                            if is_selected {
                                rgb(0xffffff)
                            } else {
                                theme.text_muted
                            },
                            theme.text_primary,
                            cx,
                            move |this, cx| {
                                if this
                                    .connections
                                    .navigator_mut()
                                    .nav_table_expanded
                                    .contains(&t_key_for_chev)
                                {
                                    this.connections
                                        .navigator_mut()
                                        .nav_table_expanded
                                        .remove(&t_key_for_chev);
                                } else {
                                    this.connections
                                        .navigator_mut()
                                        .nav_table_expanded
                                        .insert(t_key_for_chev.clone());
                                    this.connections
                                        .navigator_mut()
                                        .nav_subfolder_expanded
                                        .insert(format!("{}.columns", t_key_for_chev));
                                    this.load_expanded_catalog_folders(cx);
                                }
                            },
                        ))
                        .child(img("icons/table.svg").w(px(16.0)).h(px(16.0)))
                        .child(
                            div()
                                .font_weight(if is_selected {
                                    FontWeight::BOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if is_selected {
                                    rgb(0xffffff)
                                } else {
                                    theme.text_primary
                                })
                                .child(t.name.clone()),
                        ),
                )
                .child(if let Some(rows) = t.estimated_rows {
                    let count_str = if rows >= 1_000_000 {
                        format!("{:.1}M", rows as f64 / 1_000_000.0)
                    } else if rows >= 1_000 {
                        format!("{}K", rows / 1_000)
                    } else {
                        format!("{}", rows)
                    };
                    div()
                        .px_1()
                        .border_1()
                        .border_color(if is_selected {
                            rgb(0x2874ba)
                        } else {
                            theme.border
                        })
                        .rounded_xs()
                        .text_size(px(10.0))
                        .text_color(if is_selected {
                            rgb(0x89c5ff)
                        } else {
                            theme.text_muted
                        })
                        .child(count_str)
                        .into_any_element()
                } else {
                    div().into_any_element()
                }),
        );

        // Level 7: Dropdown folders under table (Columns, Constraints, Foreign Keys, Indexes, Dependencies, References, Partitions, Triggers, Rules, Policies)
        if is_table_exp {
            nav_tree = self.append_table_details(nav_tree, table_schema, table_name, table_key, cx);
        }

        nav_tree
    }
}
