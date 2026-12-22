//! Parameter binding modal dialog.
//!
//! Intercepts queries containing unbound named (`:param`, `@param`) or positional (`$1`, `?1`)
//! parameters, prompts the user with typed input fields, provides live SQL preview with
//! safe escaping, remembers entered values for the tab session, and executes upon confirmation.

use super::script_tools::tool;
use super::*;
use sql_intel::{
    AtSignMode, ParamBinding, ParamDialect, ParamType, ScannerStyle, StringEscapes,
    distinct_parameter_names, extract_parameters_with_dialect, format_param_value,
    substitute_parameters_with_dialect,
};

const OMITTED_STATEMENT: &str = "-- statement with bound values omitted";

/// Pairs each executed statement with the text the SQL log may show instead.
/// When the template and executed statements cannot be matched one to one, the
/// executed text is replaced by a placeholder so a bound value cannot leak.
pub(super) fn build_redactions(
    executed: &str,
    template: &str,
    executed_parts: &[String],
    template_parts: &[String],
) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut push = |text: &str, replacement: &str| {
        // The executed text may reach the driver trimmed or without its semicolon.
        for variant in [text, text.trim().trim_end_matches(';').trim()] {
            if !variant.is_empty()
                && variant != replacement
                && !pairs.iter().any(|(known, _)| known == variant)
            {
                pairs.push((variant.to_owned(), replacement.to_owned()));
            }
        }
    };
    if !executed_parts.is_empty() && executed_parts.len() == template_parts.len() {
        for (part, original) in executed_parts.iter().zip(template_parts) {
            push(part, original);
        }
        push(executed, template);
    } else if executed_parts.is_empty() {
        push(executed, template);
    } else {
        for part in executed_parts {
            push(part, OMITTED_STATEMENT);
        }
        push(executed, OMITTED_STATEMENT);
    }
    pairs
}

/// Collects non-empty bound values from `bindings` (ignoring NULL parameters) so
/// error redaction can scrub echoed literals without touching SQL keywords. The literal
/// written into the SQL is collected too, since a server echoes that form rather than the
/// typed value (for example a MySQL `(_utf8mb4 X'..')` hex string).
pub(super) fn collect_bound_values(
    bindings: &[ParamInputState],
    dialect: ParamDialect,
) -> Vec<String> {
    let mut values = Vec::new();
    let mut push = |candidate: &str| {
        if !candidate.is_empty() && !values.iter().any(|known| known == candidate) {
            values.push(candidate.to_owned());
        }
    };
    for binding in bindings {
        if binding.param_type == ParamType::Null {
            continue;
        }
        push(&binding.value_text);
        push(binding.value_text.trim());
        // Other types are written as typed or as keywords (`TRUE`), which must stay readable.
        if !matches!(
            binding.param_type,
            ParamType::String | ParamType::Date | ParamType::Float
        ) {
            continue;
        }
        let Ok(literal) = format_param_value(binding.param_type, &binding.value_text, dialect)
        else {
            continue;
        };
        if binding.param_type == ParamType::Float {
            // `12` is written as `12.0` and `-12` as `(-12.0)`; a server echoes the number alone.
            push(literal.trim_matches(['(', ')']));
            continue;
        }
        push(&literal);
        // SQL Server splits a value after a backslash that precedes a line break into several
        // quoted parts, and a syntax error echoes only one of them.
        for part in quoted_parts(&literal) {
            if part.chars().count() >= MIN_REDACTED_FRAGMENT_CHARS {
                push(&part);
            }
        }
        if let Some(hex) = literal
            .strip_prefix("(_utf8mb4 X'")
            .and_then(|rest| rest.strip_suffix("')"))
        {
            push(hex);
            // MySQL and MariaDB cut the text after "near" to 80 characters (ER_PARSE_ERROR
            // `%-.80s`), so an echo may hold only the start of the hex digits. Scrub every
            // start long enough not to match unrelated words; shorter ones reveal under 4 bytes.
            for len in
                (MIN_REDACTED_FRAGMENT_CHARS..hex.len().min(PARSE_ERROR_ECHO_CHARS + 1)).rev()
            {
                push(&hex[..len]);
            }
        }
    }
    values
}

/// Characters of statement text a MySQL/MariaDB syntax error repeats after "near".
const PARSE_ERROR_ECHO_CHARS: usize = 80;
/// Shortest piece of a written value that redaction scrubs on its own (a hex string start
/// of 4 bytes, or one part of a split SQL Server value); shorter pieces would match ordinary
/// words in error messages.
const MIN_REDACTED_FRAGMENT_CHARS: usize = 8;

/// The contents of each `'...'` literal in `literal`, with `''` read as `'`.
fn quoted_parts(literal: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut chars = literal.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\'' {
            continue;
        }
        let mut part = String::new();
        while let Some(c) = chars.next() {
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    chars.next();
                } else {
                    break;
                }
            }
            part.push(c);
        }
        parts.push(part);
    }
    parts
}

pub(super) fn param_dialect(provider: DbDriverKind) -> ParamDialect {
    let at_sign = match provider {
        DbDriverKind::MySql | DbDriverKind::MariaDb | DbDriverKind::SqlServer => {
            AtSignMode::ServerVariable
        }
        _ => AtSignMode::BindParameter,
    };
    // MySQL's default; a session with NO_BACKSLASH_ESCAPES or ANSI_QUOTES is not detected.
    let string_escapes = match provider {
        DbDriverKind::MySql | DbDriverKind::MariaDb => StringEscapes::Backslash,
        DbDriverKind::Postgres => StringEscapes::PostgresEscapeStrings,
        DbDriverKind::SqlServer
        | DbDriverKind::Oracle
        | DbDriverKind::Db2
        | DbDriverKind::Sqlite => StringEscapes::Standard,
    };
    let scanner = match provider {
        DbDriverKind::MySql | DbDriverKind::MariaDb => ScannerStyle::MySql,
        DbDriverKind::Postgres => ScannerStyle::Postgres,
        DbDriverKind::SqlServer => ScannerStyle::SqlServer,
        DbDriverKind::Sqlite => ScannerStyle::Sqlite,
        DbDriverKind::Oracle => ScannerStyle::Oracle,
        DbDriverKind::Db2 => ScannerStyle::Standard,
    };
    ParamDialect {
        at_sign,
        string_escapes,
        scanner,
    }
}

#[derive(Debug, Clone)]
pub struct ParamInputState {
    pub name: String,
    pub param_type: ParamType,
    pub value_text: String,
    pub value_caret: usize,
    pub value_anchor: Option<usize>,
    pub value_history: LineHistory,
}

pub struct ParameterBindingModal {
    dialect: ParamDialect,
    pub tab_id: u64,
    pub original_sql: String,
    pub is_explain: bool,
    explicit_selection: bool,
    pub explain_analyze: bool,
    pub active_field: usize,
    pub bindings: Vec<ParamInputState>,
    pub preview_sql: String,
    pub error_message: Option<String>,
}

impl ParameterBindingModal {
    pub fn new(
        tab_id: u64,
        sql: String,
        is_explain: bool,
        explain_analyze: bool,
        saved_params: &std::collections::HashMap<String, (ParamType, String)>,
        provider: DbDriverKind,
    ) -> Self {
        let dialect = param_dialect(provider);
        let params = extract_parameters_with_dialect(&sql, dialect);
        let names = distinct_parameter_names(&params);

        let mut bindings = Vec::new();
        for name in names {
            let (pt, val) = if let Some((saved_type, saved_val)) = saved_params.get(&name) {
                (*saved_type, saved_val.clone())
            } else {
                (ParamType::String, String::new())
            };

            bindings.push(ParamInputState {
                name,
                param_type: pt,
                value_text: val.clone(),
                value_caret: val.len(),
                value_anchor: None,
                value_history: LineHistory::new(),
            });
        }

        let mut modal = Self {
            dialect,
            tab_id,
            original_sql: sql,
            is_explain,
            explicit_selection: false,
            explain_analyze,
            active_field: 0,
            bindings,
            preview_sql: String::new(),
            error_message: None,
        };

        modal.update_preview();
        modal
    }

    pub fn update_preview(&mut self) {
        let param_bindings: Vec<ParamBinding> = self
            .bindings
            .iter()
            .map(|b| ParamBinding {
                name: b.name.clone(),
                param_type: b.param_type,
                value: b.value_text.clone(),
            })
            .collect();

        match substitute_parameters_with_dialect(&self.original_sql, &param_bindings, self.dialect)
        {
            Ok(sql) => {
                self.preview_sql = sql;
                self.error_message = None;
            }
            Err(err) => {
                self.preview_sql.clear();
                self.error_message = Some(err);
            }
        }
    }

    pub fn next_field(&mut self) {
        if !self.bindings.is_empty() {
            self.active_field = (self.active_field + 1) % self.bindings.len();
        }
    }

    pub fn prev_field(&mut self) {
        if !self.bindings.is_empty() {
            if self.active_field == 0 {
                self.active_field = self.bindings.len() - 1;
            } else {
                self.active_field -= 1;
            }
        }
    }
}

impl Workspace {
    pub(super) fn open_parameter_binding_modal(
        &mut self,
        tab_id: u64,
        sql: String,
        is_explain: bool,
        explain_analyze: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(tab_idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return;
        };
        let mut modal = ParameterBindingModal::new(
            tab_id,
            sql,
            is_explain,
            explain_analyze,
            &self.tabs[tab_idx].saved_params,
            self.tab_provider(tab_idx),
        );
        modal.explicit_selection = self.tabs[tab_idx].editor.buffer.selection().is_some();
        self.params_modal = Some(modal);
        cx.notify();
    }

    pub(super) fn execute_parameter_modal(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = &mut self.params_modal else {
            return;
        };
        modal.update_preview();
        if let Some(err) = &modal.error_message {
            let msg = err.clone();
            if let Some(tab_idx) = self.tabs.iter().position(|t| t.id == modal.tab_id) {
                self.tabs[tab_idx].current_result.last_error = Some(msg);
            }
            cx.notify();
            return;
        }

        let tab_id = modal.tab_id;
        let is_explain = modal.is_explain;
        let explicit_selection = modal.explicit_selection;
        let explain_analyze = modal.explain_analyze;
        let substituted_sql = modal.preview_sql.clone();
        let original_sql = modal.original_sql.clone();
        let bound_values = collect_bound_values(&modal.bindings, modal.dialect);

        // Save parameter bindings in tab session
        if let Some(tab_idx) = self.tabs.iter().position(|t| t.id == tab_id) {
            for b in &modal.bindings {
                self.tabs[tab_idx]
                    .saved_params
                    .insert(b.name.clone(), (b.param_type, b.value_text.clone()));
            }
        }

        self.params_modal = None;

        let Some(tab_idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return;
        };

        if is_explain {
            let kind = self.tab_provider(tab_idx);
            match super::query_plan::plan_statement(kind, &substituted_sql, explain_analyze) {
                Ok(explain_stmt) => {
                    let Some(driver) = self.tab_session(tab_idx).driver.clone() else {
                        let owner = self.tabs[tab_idx].connection_id.clone();
                        self.edit_saved_connection(owner.as_deref());
                        cx.notify();
                        return;
                    };
                    let mut redactions =
                        build_redactions(&substituted_sql, &original_sql, &[], &[]);
                    if let Ok(template_plan) =
                        super::query_plan::plan_statement(kind, &original_sql, explain_analyze)
                    {
                        redactions.extend(build_redactions(
                            &explain_stmt,
                            &template_plan,
                            &[],
                            &[],
                        ));
                    }
                    self.pending_redactions = Some((
                        tab_id,
                        db_wire::sql_observer::RedactionRules {
                            statements: redactions,
                            values: bound_values,
                        },
                    ));
                    self.start_pinned_plan(tab_idx, driver, explain_stmt, explain_analyze, cx);
                }
                Err(error) => {
                    self.tabs[tab_idx].current_result.last_error = Some(error.to_string())
                }
            }
        } else if self.tabs[tab_idx].is_script()
            && let Some(driver) = self.tab_session(tab_idx).driver.clone()
            && driver.supports_script_session()
        {
            let provider = self.tab_provider(tab_idx);
            let parsed = if explicit_selection {
                super::sql_script::split_selected_for_provider(&substituted_sql, provider)
            } else {
                super::sql_script::split_for_provider(&substituted_sql, provider)
            };
            match parsed {
                Ok(statements) if !statements.is_empty() => {
                    let template_statements = if explicit_selection {
                        super::sql_script::split_selected_for_provider(&original_sql, provider)
                    } else {
                        super::sql_script::split_for_provider(&original_sql, provider)
                    }
                    .unwrap_or_default();
                    self.pending_redactions = Some((
                        tab_id,
                        db_wire::sql_observer::RedactionRules {
                            statements: build_redactions(
                                &substituted_sql,
                                &original_sql,
                                &statements,
                                &template_statements,
                            ),
                            values: bound_values,
                        },
                    ));
                    self.start_pinned_script(tab_idx, driver, statements, cx)
                }
                Ok(_) => {}
                Err(error) => {
                    self.tabs[tab_idx].current_result.last_error = Some(error);
                    cx.notify();
                }
            }
        } else {
            let tab = &mut self.tabs[tab_idx];
            tab.pending_statements.clear();
            tab.script_status = None;
            tab.new_script_result(substituted_sql.clone());

            let (paged_sql, paged) = self.build_fetch_query(tab_idx, 0);
            let mut redactions = build_redactions(&substituted_sql, &original_sql, &[], &[]);
            // The paged wrapper may embed the statement differently, so also map the
            // whole first page onto the template.
            let template_page = db_wire::sql_observer::apply_redactions(&paged_sql, &redactions);
            if template_page != paged_sql {
                redactions.insert(0, (paged_sql.clone(), template_page));
            }
            self.pending_redactions = Some((
                tab_id,
                db_wire::sql_observer::RedactionRules {
                    statements: redactions,
                    values: bound_values,
                },
            ));
            self.start_query(tab_idx, paged_sql, paged, false, cx);
        }

        cx.notify();
    }

    pub(super) fn handle_params_modal_key(&mut self, key: &Keystroke, cx: &mut Context<Self>) {
        let Some(modal) = &mut self.params_modal else {
            return;
        };

        if key.key == "escape" {
            self.params_modal = None;
            self.focus_script_editor(true);
            cx.notify();
            return;
        }

        if key.key == "enter" || key.key == "return" {
            self.execute_parameter_modal(cx);
            return;
        }

        if key.key == "tab" {
            if key.modifiers.shift {
                modal.prev_field();
            } else {
                modal.next_field();
            }
            cx.notify();
            return;
        }

        let field_idx = modal.active_field;
        if let Some(field) = modal.bindings.get_mut(field_idx) {
            let input = LineInput {
                text: &mut field.value_text,
                caret: &mut field.value_caret,
                anchor: &mut field.value_anchor,
                digits_only: false,
                history: &mut field.value_history,
            };
            if handle_line_key(input, key, cx) {
                modal.update_preview();
                cx.notify();
            }
        }
    }

    pub(super) fn render_params_modal(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let modal = self.params_modal.as_ref().unwrap();
        let theme = &self.theme;

        let mut bindings_list = div()
            .id("param-bindings-list")
            .flex()
            .flex_col()
            .gap_2()
            .max_h(px(260.0))
            .overflow_y_scroll()
            .p_1();

        for (idx, b) in modal.bindings.iter().enumerate() {
            let is_active = idx == modal.active_field;
            let weak = cx.entity().downgrade();
            let pick: CaretPick = std::rc::Rc::new(move |index, kind, _, cx| {
                if let Some(app) = weak.upgrade() {
                    app.update(cx, |this, cx| {
                        if let Some(m) = &mut this.params_modal {
                            m.active_field = idx;
                            if let Some(field) = m.bindings.get_mut(idx) {
                                apply_pick(
                                    &mut field.value_caret,
                                    &mut field.value_anchor,
                                    index,
                                    kind,
                                    true,
                                );
                                cx.notify();
                            }
                        }
                    });
                }
            });

            let current_type = b.param_type;
            let type_pills = div().flex().items_center().gap_1().children(
                ParamType::all().iter().enumerate().map(|(p_idx, &pt)| {
                    let is_sel = pt == current_type;
                    div()
                        .id(ElementId::NamedInteger(
                            "param-type-pill".into(),
                            (idx * 100 + p_idx) as u64,
                        ))
                        .px_1p5()
                        .py_0p5()
                        .rounded_xs()
                        .cursor_pointer()
                        .text_size(px(10.5))
                        .bg(if is_sel {
                            theme.bg_surface_selected
                        } else {
                            theme.bg_app
                        })
                        .text_color(if is_sel {
                            rgb(0xffffff)
                        } else {
                            theme.text_secondary
                        })
                        .hover(move |s| {
                            if !is_sel {
                                s.bg(theme.bg_surface_hover)
                            } else {
                                s
                            }
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(m) = &mut this.params_modal
                                && let Some(field) = m.bindings.get_mut(idx)
                            {
                                field.param_type = pt;
                                m.update_preview();
                                cx.notify();
                            }
                        }))
                        .child(pt.label())
                }),
            );

            bindings_list = bindings_list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_xs()
                    .border_1()
                    .border_color(if is_active {
                        theme.border_focused
                    } else {
                        theme.border
                    })
                    .bg(if is_active {
                        theme.bg_surface_hover
                    } else {
                        theme.bg_surface
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .text_size(px(12.5))
                                    .text_color(theme.text_warning)
                                    .child(b.name.clone()),
                            )
                            .child(type_pills),
                    )
                    .child(
                        ui_editor::line_input::pick_surface(div(), usize::MAX, &pick)
                            .px_2()
                            .py_1()
                            .border_1()
                            .border_color(if is_active {
                                theme.border_focused
                            } else {
                                theme.border
                            })
                            .rounded_xs()
                            .bg(theme.bg_app)
                            .child(render_field_content(
                                &b.value_text,
                                if b.param_type == ParamType::Null {
                                    "NULL (value ignored)"
                                } else {
                                    "Enter parameter value..."
                                },
                                is_active,
                                if is_active { b.value_anchor } else { None },
                                b.value_caret,
                                true,
                                theme,
                                &pick,
                            )),
                    ),
            );
        }

        let preview_box = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_secondary)
                    .child("Substituted SQL Preview:"),
            )
            .child(
                div()
                    .id("param-sql-preview-text")
                    .p_2p5()
                    .rounded_xs()
                    .bg(theme.bg_app)
                    .border_1()
                    .border_color(if modal.error_message.is_some() {
                        rgb(0xf85149)
                    } else {
                        theme.border
                    })
                    .max_h(px(120.0))
                    .overflow_y_scroll()
                    .text_size(px(11.5))
                    .font_family(".AppleSystemUIFontMonospaced")
                    .text_color(if modal.error_message.is_some() {
                        rgb(0xf85149)
                    } else {
                        theme.text_primary
                    })
                    .child(
                        modal
                            .error_message
                            .as_deref()
                            .unwrap_or(&modal.preview_sql)
                            .to_string(),
                    ),
            );

        let dialog = div()
            .w(px(640.0))
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .rounded_md()
            .bg(theme.bg_surface)
            .border_1()
            .border_color(theme.border_focused)
            .shadow_lg()
            .text_color(theme.text_primary)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::BOLD)
                            .child("Bind Query Parameters"),
                    )
                    .child(
                        tool("✕ Close").on_click(cx.listener(|this, _, _, cx| {
                            this.params_modal = None;
                            this.focus_script_editor(true);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.text_secondary)
                    .child(
                        "The SQL query contains parameter placeholders. Provide typed values to safely substitute before execution.",
                    ),
            )
            .child(bindings_list)
            .child(preview_box)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child("Tab moves between fields • Cmd+Enter executes"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(tool("Cancel (Esc)").on_click(cx.listener(|this, _, _, cx| {
                                this.params_modal = None;
                                this.focus_script_editor(true);
                                cx.notify();
                            })))
                            .child(
                                tool(if modal.is_explain {
                                    "Execute Explain"
                                } else {
                                    "Execute Query"
                                })
                                .bg(if modal.error_message.is_some() {
                                    theme.bg_surface
                                } else {
                                    rgb(0x238636)
                                })
                                .text_color(if modal.error_message.is_some() {
                                    theme.text_muted
                                } else {
                                    rgb(0xffffff)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.execute_parameter_modal(cx);
                                })),
                            ),
                    ),
            );

        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000088))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(dialog)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        OMITTED_STATEMENT, ParamInputState, ParameterBindingModal, build_redactions,
        collect_bound_values,
    };
    use db_wire::sql_observer::{RedactionRules, apply_redactions, redact_error};
    use ui_editor::line_input::LineHistory;

    const SECRET: &str = "qa_hidden_binding_w04";

    #[test]
    fn collects_non_null_bound_values_and_redacts_postgres_syntax_errors() {
        let bindings = vec![
            ParamInputState {
                name: "n".into(),
                param_type: ParamType::Integer,
                value_text: SECRET.into(),
                value_caret: 0,
                value_anchor: None,
                value_history: LineHistory::default(),
            },
            ParamInputState {
                name: "empty".into(),
                param_type: ParamType::Null,
                value_text: "NULL".into(),
                value_caret: 0,
                value_anchor: None,
                value_history: LineHistory::default(),
            },
        ];
        let values = collect_bound_values(
            &bindings,
            super::param_dialect(db_wire::DbDriverKind::Postgres),
        );
        assert_eq!(values, vec![SECRET.to_owned()]);
        let rules = RedactionRules {
            statements: Vec::new(),
            values,
        };
        let pg_err = format!(r#"invalid input syntax for type integer: "{SECRET}""#);
        let redacted = redact_error(&pg_err, &rules);
        assert!(!redacted.contains(SECRET));
        assert!(redacted.contains("\"<redacted>\""));
    }

    #[test]
    fn single_statement_log_shows_the_template_not_the_bound_value() {
        let executed = format!("SELECT * FROM t WHERE name = '{SECRET}';");
        let template = "SELECT * FROM t WHERE name = :name;";
        let pairs = build_redactions(&executed, template, &[], &[]);
        assert_eq!(apply_redactions(&executed, &pairs), template);
        // Reaches the driver without its semicolon or inside a wrapper.
        let wrapped = format!("EXPLAIN SELECT * FROM t WHERE name = '{SECRET}'");
        assert!(!apply_redactions(&wrapped, &pairs).contains(SECRET));
        assert_eq!(apply_redactions("BEGIN", &pairs), "BEGIN");
    }

    #[test]
    fn script_statements_pair_one_to_one() {
        let executed = vec![format!("SELECT '{SECRET}'"), "SELECT 2".to_owned()];
        let template = vec!["SELECT :a".to_owned(), "SELECT 2".to_owned()];
        let pairs = build_redactions("", "", &executed, &template);
        assert_eq!(apply_redactions(&executed[0], &pairs), "SELECT :a");
        assert_eq!(apply_redactions("SELECT 2", &pairs), "SELECT 2");
    }

    #[test]
    fn unmatched_statement_counts_never_leak_the_value() {
        let executed = vec![format!("SELECT '{SECRET}'"), "SELECT 2".to_owned()];
        let template = vec!["SELECT :a; SELECT 2".to_owned()];
        let pairs = build_redactions(
            &executed.join(";"),
            "SELECT :a; SELECT 2",
            &executed,
            &template,
        );
        assert_eq!(apply_redactions(&executed[0], &pairs), OMITTED_STATEMENT);
        assert!(!apply_redactions(&executed.join(";"), &pairs).contains(SECRET));
    }

    use sql_intel::ParamType;
    use std::collections::HashMap;

    #[test]
    fn mysql_modal_preview_executes_on_the_same_live_tab_session() {
        use db_wire::script::{ScriptControl, ScriptEvent, TabSession, run_tab_script};
        use db_wire::{ConnectionConfig, DbDriverKind, MySqlDriver, StreamEvent};
        use std::sync::Arc;
        let Ok(port) = std::env::var("FASTDB_TEST_MYSQL_PORT") else {
            assert!(
                std::env::var_os("FASTDB_REQUIRE_DB_TESTS").is_none(),
                "FASTDB_TEST_MYSQL_PORT required"
            );
            eprintln!("skipped: FASTDB_TEST_MYSQL_PORT not set");
            return;
        };
        let driver = Arc::new(MySqlDriver::new(ConnectionConfig {
            driver: DbDriverKind::MySql,
            host: std::env::var("FASTDB_TEST_MYSQL_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
            port: port.parse().unwrap(),
            database: std::env::var("FASTDB_TEST_MYSQL_DATABASE")
                .unwrap_or_else(|_| "mysql".into()),
            user: std::env::var("FASTDB_TEST_MYSQL_USER").unwrap_or_else(|_| "root".into()),
            password: std::env::var("FASTDB_TEST_MYSQL_PASSWORD").ok(),
            use_unix_socket: false,
            ..Default::default()
        }));
        db_wire::get_runtime().block_on(async {
            let owner = Arc::new(TabSession::default());
            for (sql, value, expected) in [
                ("SET @fastdb_counter$1 = :initial", "40", None),
                ("SELECT @fastdb_counter$1 + :delta", "2", Some(b"42".to_vec())),
            ] {
                let mut modal = ParameterBindingModal::new(1, sql.into(), false, false, &HashMap::new(), DbDriverKind::MySql);
                assert_eq!(modal.bindings.len(), 1);
                modal.bindings[0].param_type = ParamType::Integer;
                modal.bindings[0].value_text = value.into();
                modal.update_preview();
                assert!(modal.error_message.is_none());
                let statements = sql_intel::split_session_script(&modal.preview_sql).unwrap();
                let (tx, rx) = flume::unbounded();
                run_tab_script(driver.clone(), statements, Arc::new(ScriptControl::default()), tx, Arc::downgrade(&owner)).await;
                let events: Vec<_> = rx.drain().collect();
                assert!(events.iter().any(|event| matches!(event, ScriptEvent::Finished(outcome) if outcome.error.is_none() && outcome.cleanup_error.is_none() && !outcome.cancelled)), "{events:?}");
                if let Some(expected) = expected {
                    let actual = events.iter().find_map(|event| match event {
                        ScriptEvent::Stream(StreamEvent::SchemaReady(pager)) => pager.get_cell(0, 0),
                        _ => None,
                    });
                    assert_eq!(actual, Some(expected));
                }
            }
            owner.close();
        });
    }

    #[test]
    fn only_mysql_family_providers_read_backslash_escapes_in_string_literals() {
        let sql = r"SELECT 'it\'s :x', :y";
        let names = |provider| {
            ParameterBindingModal::new(1, sql.into(), false, false, &HashMap::new(), provider)
                .bindings
                .into_iter()
                .map(|binding| binding.name)
                .collect::<Vec<_>>()
        };
        for provider in [db_wire::DbDriverKind::MySql, db_wire::DbDriverKind::MariaDb] {
            assert_eq!(names(provider), vec![":y"]);
        }
        for provider in [
            db_wire::DbDriverKind::Postgres,
            db_wire::DbDriverKind::Sqlite,
            db_wire::DbDriverKind::SqlServer,
        ] {
            // The backslash is literal, so the literal ends at `\'` and `:x` is a parameter.
            assert_eq!(names(provider), vec![":x"]);
        }
    }

    #[test]
    fn modal_preview_writes_backslashes_with_each_providers_literal_rule() {
        use db_wire::DbDriverKind::*;
        for (provider, expected) in [
            (MySql, "SELECT (_utf8mb4 X'433A5C646972204F27436F6E6E6F72')"),
            (
                MariaDb,
                "SELECT (_utf8mb4 X'433A5C646972204F27436F6E6E6F72')",
            ),
            (Postgres, r"SELECT E'C:\\dir O''Connor'"),
            (Sqlite, r"SELECT 'C:\dir O''Connor'"),
            (SqlServer, r"SELECT 'C:\dir O''Connor'"),
            (Oracle, r"SELECT 'C:\dir O''Connor'"),
            (Db2, r"SELECT 'C:\dir O''Connor'"),
        ] {
            let mut modal = ParameterBindingModal::new(
                1,
                "SELECT :p".into(),
                false,
                false,
                &HashMap::new(),
                provider,
            );
            modal.bindings[0].value_text = r"C:\dir O'Connor".into();
            modal.update_preview();
            assert_eq!(modal.preview_sql, expected, "{provider:?}");
        }
    }

    #[test]
    fn only_string_and_date_literals_are_collected_for_redaction() {
        let input = |param_type, value: &str| ParamInputState {
            name: "p".into(),
            param_type,
            value_text: value.into(),
            value_caret: 0,
            value_anchor: None,
            value_history: LineHistory::default(),
        };
        let bindings = vec![
            input(ParamType::Boolean, "yes"),
            input(ParamType::Integer, "-5"),
            input(ParamType::String, "it's"),
            input(ParamType::Date, "2024-01-02"),
        ];
        let values = collect_bound_values(
            &bindings,
            super::param_dialect(db_wire::DbDriverKind::MySql),
        );
        // `TRUE` and `(-5)` would scrub SQL keywords and numbers from every error message.
        assert_eq!(
            values,
            vec!["yes", "-5", "it's", "'it''s'", "2024-01-02", "'2024-01-02'"]
        );
    }

    #[test]
    fn float_values_are_redacted_in_the_form_written_into_the_sql() {
        for (typed, echoed) in [
            ("12", "12.0"),
            (".5", "0.5"),
            ("-7", "-7.0"),
            ("1e+5", "1e5"),
        ] {
            let bindings = vec![ParamInputState {
                name: "p".into(),
                param_type: ParamType::Float,
                value_text: typed.into(),
                value_caret: 0,
                value_anchor: None,
                value_history: LineHistory::default(),
            }];
            let rules = RedactionRules {
                statements: Vec::new(),
                values: collect_bound_values(
                    &bindings,
                    super::param_dialect(db_wire::DbDriverKind::Postgres),
                ),
            };
            for value in [typed, echoed] {
                assert_eq!(
                    redact_error(&format!("invalid value: \"{value}\""), &rules),
                    "invalid value: \"<redacted>\"",
                    "{typed:?}"
                );
            }
        }
    }

    #[test]
    fn each_part_of_a_split_sql_server_value_is_redacted() {
        let value = "C:\\private_dir\\\nqa_hidden_binding_w04\\\r\nab\\\ncd";
        let bindings = vec![ParamInputState {
            name: "p".into(),
            param_type: ParamType::String,
            value_text: value.into(),
            value_caret: 0,
            value_anchor: None,
            value_history: LineHistory::default(),
        }];
        let dialect = super::param_dialect(db_wire::DbDriverKind::SqlServer);
        let literal = sql_intel::format_param_value(ParamType::String, value, dialect).unwrap();
        assert_eq!(
            literal,
            "(CAST('C:\\private_dir\\' AS VARCHAR(MAX)) + '\nqa_hidden_binding_w04\\' + '\r\nab\\' + '\ncd')"
        );
        let values = collect_bound_values(&bindings, dialect);
        let rules = RedactionRules {
            statements: Vec::new(),
            values: values.clone(),
        };
        // A syntax error echoes one literal of the concatenation, not the whole value.
        for part in ["C:\\private_dir\\", "\nqa_hidden_binding_w04\\"] {
            let error = format!("Incorrect syntax near '{part}'.");
            let redacted = redact_error(&error, &rules);
            assert!(!redacted.contains(part), "{redacted:?}");
        }
        // Parts shorter than 8 characters would scrub unrelated words from every error.
        assert!(
            !values.iter().any(|v| v == "\r\nab\\" || v == "\ncd"),
            "{values:?}"
        );
    }

    #[test]
    fn mysql_hex_string_values_are_redacted_from_server_echoes() {
        let value = r"C:\private\qa_hidden_binding_w04\a path long enough to be cut by the echo";
        let bindings = vec![ParamInputState {
            name: "p".into(),
            param_type: ParamType::String,
            value_text: value.into(),
            value_caret: 0,
            value_anchor: None,
            value_history: LineHistory::default(),
        }];
        let dialect = super::param_dialect(db_wire::DbDriverKind::MySql);
        let literal = sql_intel::format_param_value(ParamType::String, value, dialect).unwrap();
        let hex: String = value.bytes().map(|b| format!("{b:02X}")).collect();
        assert_eq!(literal, format!("(_utf8mb4 X'{hex}')"));
        let rules = RedactionRules {
            statements: Vec::new(),
            values: collect_bound_values(&bindings, dialect),
        };
        // MySQL and MariaDB echo at most 80 characters after "near" (ER_PARSE_ERROR `%-.80s`),
        // starting at the token where parsing failed.
        let statement = format!("SELECT {literal} FROM");
        for from in ["(_utf8mb4", "X'"] {
            let at = statement.find(from).unwrap();
            for width in [80, 40, 20] {
                let echoed: String = statement[at..].chars().take(width).collect();
                let error = format!(
                    "You have an error in your SQL syntax; check the manual near '{echoed}' at line 1"
                );
                let redacted = redact_error(&error, &rules);
                assert!(!redacted.contains(&hex[..8]), "{redacted}");
            }
        }
        let full = format!("Incorrect value {literal} and '{hex}'");
        let redacted = redact_error(&full, &rules);
        assert!(!redacted.contains(&hex[..8]), "{redacted}");
    }

    #[test]
    fn mysql_backslash_values_pass_the_run_script_splitter() {
        for provider in [db_wire::DbDriverKind::MySql, db_wire::DbDriverKind::MariaDb] {
            let mut modal = ParameterBindingModal::new(
                1,
                "SELECT :p; SELECT 2".into(),
                false,
                false,
                &HashMap::new(),
                provider,
            );
            modal.bindings[0].value_text = r"ends\".into();
            modal.update_preview();
            assert_eq!(
                super::super::sql_script::split_for_provider(&modal.preview_sql, provider).unwrap(),
                vec![
                    "SELECT (_utf8mb4 X'656E64735C')".to_string(),
                    "SELECT 2".to_string()
                ],
                "{provider:?}"
            );
        }
    }

    #[test]
    fn mysql_modal_preserves_server_variables_and_binds_only_client_parameters() {
        for provider in [db_wire::DbDriverKind::MySql, db_wire::DbDriverKind::MariaDb] {
            let mut modal = ParameterBindingModal::new(
                1,
                "SET @counter = :initial; SELECT @counter + ?".into(),
                false,
                false,
                &HashMap::new(),
                provider,
            );
            assert_eq!(
                modal
                    .bindings
                    .iter()
                    .map(|binding| binding.name.as_str())
                    .collect::<Vec<_>>(),
                vec![":initial", "?1"]
            );
            for (binding, value) in modal.bindings.iter_mut().zip(["40", "2"]) {
                binding.param_type = ParamType::Integer;
                binding.value_text = value.into();
            }
            modal.update_preview();
            assert_eq!(modal.preview_sql, "SET @counter = 40; SELECT @counter + 2");
            assert!(modal.error_message.is_none());
            let native = ParameterBindingModal::new(
                1,
                "SELECT @counter, @@version".into(),
                false,
                false,
                &HashMap::new(),
                provider,
            );
            assert!(native.bindings.is_empty());
            assert_eq!(native.preview_sql, "SELECT @counter, @@version");
        }
    }

    #[test]
    fn parameter_modal_init_and_preview() {
        let sql = "SELECT * FROM users WHERE id = :id AND active = :status;".to_string();
        let saved = HashMap::new();
        let mut modal = ParameterBindingModal::new(
            1,
            sql,
            false,
            false,
            &saved,
            db_wire::DbDriverKind::Postgres,
        );

        assert_eq!(modal.bindings.len(), 2);
        assert_eq!(modal.bindings[0].name, ":id");
        assert_eq!(modal.bindings[1].name, ":status");

        // Set values and types
        modal.bindings[0].param_type = ParamType::Integer;
        modal.bindings[0].value_text = "42".into();

        modal.bindings[1].param_type = ParamType::Boolean;
        modal.bindings[1].value_text = "true".into();

        modal.update_preview();
        assert!(modal.error_message.is_none());
        assert_eq!(
            modal.preview_sql,
            "SELECT * FROM users WHERE id = 42 AND active = TRUE;"
        );

        // Field navigation
        assert_eq!(modal.active_field, 0);
        modal.next_field();
        assert_eq!(modal.active_field, 1);
        modal.next_field();
        assert_eq!(modal.active_field, 0);
        modal.prev_field();
        assert_eq!(modal.active_field, 1);
    }

    #[test]
    fn parameter_modal_catches_invalid_types() {
        let sql = "SELECT * FROM items WHERE count > :count;".to_string();
        let saved = HashMap::new();
        let mut modal = ParameterBindingModal::new(
            1,
            sql,
            false,
            false,
            &saved,
            db_wire::DbDriverKind::Postgres,
        );

        modal.bindings[0].param_type = ParamType::Integer;
        modal.bindings[0].value_text = "not_a_number".into();

        modal.update_preview();
        assert!(modal.error_message.is_some());
        assert!(
            modal
                .error_message
                .as_ref()
                .unwrap()
                .contains("Invalid integer format")
        );
    }

    #[test]
    fn parameter_modal_uses_saved_values() {
        let sql = "SELECT * FROM users WHERE dept_id = :dept_id;".to_string();
        let mut saved = HashMap::new();
        saved.insert(
            ":dept_id".to_string(),
            (ParamType::Integer, "100".to_string()),
        );

        let modal = ParameterBindingModal::new(
            1,
            sql,
            false,
            false,
            &saved,
            db_wire::DbDriverKind::Postgres,
        );
        assert_eq!(modal.bindings.len(), 1);
        assert_eq!(modal.bindings[0].param_type, ParamType::Integer);
        assert_eq!(modal.bindings[0].value_text, "100");
        assert_eq!(
            modal.preview_sql,
            "SELECT * FROM users WHERE dept_id = 100;"
        );
    }
}
