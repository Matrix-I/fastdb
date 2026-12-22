use super::connection_config::{ConnectionRepository, SavedClientIdentity, SavedSsh};
fn connections_config_path() -> std::path::PathBuf {
    platform_hal::paths::config_dir().join("connections.json")
}
use super::metadata_state::{MetadataState, MetadataStates, load_optional};
use super::*;
use db_wire::metadata::{MetadataFeature as F, MetadataSupport};

/// Navigator metadata of one connection
pub(super) struct SchemaMetadata {
    tables: Vec<TableSummary>,
    columns: Vec<(String, String, Vec<ColumnMeta>)>,
    constraints: Vec<(String, String, String, String)>,
    indexes: Vec<(String, String, String)>,
    details: Vec<(String, String, db_wire::TableDetails)>,
    states: Arc<MetadataStates>,
    foreign_keys: Vec<db_wire::ForeignKey>,
}

/// Required table discovery fails explicitly; optional readers retain independent outcomes.
async fn fetch_schema_metadata(driver: &dyn DatabaseDriver) -> Result<SchemaMetadata, String> {
    let tables = driver
        .list_tables()
        .await
        .map_err(|e| format!("Connected but failed to list tables: {e}"))?;
    let capabilities = driver.metadata_capabilities();
    let (columns, constraints, indexes, details, foreign_keys) = tokio::join!(
        load_optional(capabilities.support(F::Columns), driver.list_all_columns()),
        load_optional(
            capabilities.support(F::Constraints),
            driver.list_all_constraints()
        ),
        load_optional(capabilities.support(F::Indexes), driver.list_all_indexes()),
        load_optional(
            capabilities.support(F::TableDetails),
            driver.list_table_details()
        ),
        load_optional(
            capabilities.support(F::ForeignKeys),
            driver.list_foreign_keys()
        ),
    );
    let foreign_state = if foreign_keys.1 == MetadataState::Ready && foreign_keys.0.is_none() {
        MetadataState::Unavailable(MetadataSupport::NotImplemented)
    } else {
        foreign_keys.1
    };
    let states = Arc::new(HashMap::from([
        (F::Columns, columns.1),
        (F::Constraints, constraints.1),
        (F::Indexes, indexes.1),
        (F::TableDetails, details.1),
        (F::ForeignKeys, foreign_state),
    ]));
    Ok(SchemaMetadata {
        tables,
        columns: columns.0,
        constraints: constraints.0,
        indexes: indexes.0,
        details: details.0,
        foreign_keys: foreign_keys.0.unwrap_or_default(),
        states,
    })
}

impl Workspace {
    pub fn save_config(&self) {
        let connections = self.connections.saved_connections.clone();
        let active = self.connections.active_connection_id.clone();
        self.save_queue.connection_job(move || {
            ConnectionRepository::new(connections_config_path())
                .save(&connections, active.as_deref())
        });
    }

    pub fn test_connection(&mut self, cx: &mut Context<Self>) {
        if self.form.is_connecting {
            return;
        }

        self.form.is_connecting = true;
        self.form.test_result = None;
        cx.notify();

        let config = match self.form.available_config() {
            Ok(config) => config,
            Err(error) => {
                self.form.is_connecting = false;
                self.form.test_result = Some(Err(error));
                return;
            }
        };
        let request = self.form.begin_request();
        let snapshot = self.form.snapshot();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    // Drivers must live on the shared runtime: pools and sockets outlive this call
                    let rt = db_wire::get_runtime();

                    let timeout_duration = config.connect_timeout;
                    let outcome = rt.block_on(async {
                        tokio::time::timeout(timeout_duration, async {
                            let driver = create_driver(config)
                                .map_err(|e| format!("Driver initialization error: {:#}", e))?;
                            driver
                                .ping()
                                .await
                                .map_err(|e| format!("Ping failed: {:#}", e))?;
                            Ok::<_, String>(
                                "Connection test successful! Database responded to ping."
                                    .to_string(),
                            )
                        })
                        .await
                    });

                    match outcome {
                        Ok(Ok(msg)) => Ok(msg),
                        Ok(Err(e)) => Err(e),
                        Err(_) => {
                            Err("Connection timed out (server unreachable or offline)".to_string())
                        }
                    }
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                if !this.form.accepts(request, &snapshot) {
                    if this.form.request_id == request {
                        this.form.is_connecting = false;
                        cx.notify();
                    }
                    return;
                }
                this.form.is_connecting = false;
                match result {
                    Ok(msg) => {
                        this.form.test_result = Some(Ok(msg));
                    }
                    Err(err) => {
                        this.form.test_result = Some(Err(err.clone()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn connect_to_database(&mut self, cx: &mut Context<Self>) {
        if self.form.is_connecting {
            return;
        }

        self.form.is_connecting = true;
        self.form.test_result = None;
        cx.notify();

        let appearance = match self.form.build_appearance() {
            Ok(appearance) => appearance,
            Err(error) => {
                self.form.is_connecting = false;
                self.form.test_result = Some(Err(error));
                cx.notify();
                return;
            }
        };
        let config = match self.form.available_config() {
            Ok(config) => config,
            Err(error) => {
                self.form.is_connecting = false;
                self.form.test_result = Some(Err(error));
                if !self.form.show_connection_modal {
                    self.show_connection_error_dialog();
                }
                cx.notify();
                return;
            }
        };
        let request = self.form.begin_request();
        let snapshot = self.form.snapshot();
        let requested_id = self.form.editing_connection_id.clone();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    // Drivers must live on the shared runtime: pools and sockets outlive this call
                    let rt = db_wire::get_runtime();

                    let timeout_duration = config.connect_timeout;
                    rt.block_on(async {
                        let connected = tokio::time::timeout(timeout_duration, async {
                            let driver = create_driver(config.clone())
                                .map_err(|e| format!("Driver initialization error: {:#}", e))?;

                            driver
                                .ping()
                                .await
                                .map_err(|e| format!("Connection failed: {:#}", e))?;

                            Ok::<_, String>(driver)
                        })
                        .await;
                        let driver = connected.map_err(|_| {
                            "Connection timed out (server unreachable or request took too long)"
                                .to_string()
                        })??;
                        let metadata = tokio::time::timeout(
                            std::time::Duration::from_secs(15),
                            fetch_schema_metadata(driver.as_ref()),
                        )
                        .await
                        .map_err(|_| {
                            "Connected, but loading database metadata timed out".to_string()
                        })??;
                        Ok::<_, String>((driver, metadata, config))
                    })
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                if !this.form.accepts(request, &snapshot) {
                    if this.form.request_id == request {
                        this.form.is_connecting = false;
                        cx.notify();
                    }
                    return;
                }
                this.form.is_connecting = false;
                match result {
                    Ok((driver, metadata, config)) => {
                        let conn_id = requested_id.unwrap_or_else(|| {
                            format!(
                                "conn_{}",
                                std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .map(|d| d.as_millis())
                                    .unwrap_or(0)
                            )
                        });

                        if this.connections.sessions.contains_key(&conn_id) {
                            let disconnect = AfterSave::Disconnect(conn_id.clone());
                            if this.block_pending_grid_edit(&[], &disconnect, cx) {
                                this.form.test_result = Some(Err(
                                    "Save or Cancel pending row edits before reconnecting".into(),
                                ));
                                cx.notify();
                                return;
                            }
                            this.disconnect_by_id_now(&conn_id);
                        }
                        this.connections.active_connection_id = Some(conn_id.clone());
                        this.connections.sessions.insert(
                            conn_id.clone(),
                            ConnectionSession {
                                kind: config.driver,
                                connection_config: (config.driver == DbDriverKind::Postgres)
                                    .then(|| config.clone()),
                                driver: Some(driver),
                                ..ConnectionSession::default()
                            },
                        );
                        this.apply_schema_metadata(metadata, cx);
                        this.form.show_connection_modal = false;
                        this.form.test_result = None;

                        let conn_name = if !this.form.form_name.trim().is_empty() {
                            this.form.form_name.trim().to_string()
                        } else {
                            match config.driver {
                                DbDriverKind::Sqlite => std::path::Path::new(&config.database)
                                    .file_name()
                                    .and_then(|f| f.to_str())
                                    .unwrap_or(&config.database)
                                    .to_string(),
                                _ => {
                                    if !config.database.is_empty() {
                                        format!("{}-local", config.database)
                                    } else {
                                        format!("{:?}-conn", config.driver)
                                    }
                                }
                            }
                        };

                        let saved = SavedConnection {
                            id: conn_id.clone(),
                            name: conn_name.clone(),
                            driver: config.driver.name().to_string(),
                            host: config.host.clone(),
                            port: config.port,
                            database: config.database.clone(),
                            user: config.user.clone(),
                            password: config.password.clone(),
                            password_unavailable: config.password.is_none()
                                && this
                                    .connections
                                    .saved_connections
                                    .iter()
                                    .any(|c| c.id == conn_id && c.password_unavailable),
                            use_unix_socket: config.use_unix_socket,
                            tls_enabled: config.tls_enabled,
                            tls_ca_cert: config.tls_ca_cert.clone(),
                            ssh: config.ssh_tunnel.as_ref().map(SavedSsh::from_config),
                            client_identity: config
                                .tls_client_identity
                                .as_ref()
                                .map(SavedClientIdentity::from_config),
                            connect_timeout_secs: config.connect_timeout.as_secs() as u16,
                            appearance,
                            read_only: config.read_only,
                            application_name: config.application_name.clone(),
                        };

                        if let Some(pos) = this
                            .connections
                            .saved_connections
                            .iter()
                            .position(|c| c.id == conn_id)
                        {
                            this.connections.saved_connections[pos] = saved.clone();
                        } else {
                            this.connections.saved_connections.push(saved.clone());
                        }
                        this.connections.active_connection_id = Some(conn_id.clone());
                        this.form.editing_connection_id = Some(conn_id);
                        this.save_config();

                        this.connections.navigator_mut().nav_connection_expanded = true;
                        this.connections.navigator_mut().nav_databases_expanded = true;
                        this.connections.navigator_mut().nav_database_expanded = true;
                        this.connections.navigator_mut().nav_schemas_expanded = true;
                        this.connections.navigator_mut().nav_table_expanded.clear();
                        this.connections
                            .navigator_mut()
                            .nav_subfolder_expanded
                            .clear();
                        this.connections.navigator_mut().select_relation(None);

                        for t in this.connections.active().tables.clone() {
                            this.connections
                                .navigator_mut()
                                .nav_schema_expanded
                                .insert(t.schema.clone());
                            this.connections
                                .navigator_mut()
                                .nav_tables_expanded
                                .insert(super::navigator::table_folder_key(&t.schema));
                        }

                        let cache = this.connections.active().schema_cache.clone();
                        for tab in &mut this.tabs {
                            if tab.connection_id == this.connections.active_connection_id {
                                tab.editor.schema_cache = Some(cache.clone());
                            }
                        }
                        if let Some(tab) = this.tabs.get(this.active_tab)
                            && tab.connection_id == this.connections.active_connection_id
                            && tab.table_name.is_some()
                            && tab.active_subtab == TableSubTab::Data
                            && tab.current_result.grid.pager.is_none()
                        {
                            this.run_active_query(cx);
                        }
                        if this.navigator_filter.mode
                            == super::navigator_filter::NavigatorFilterMode::TablesAndObjects
                        {
                            this.refresh_navigator_relations(cx);
                        }
                    }
                    Err(e) => {
                        this.form.test_result = Some(Err(e.clone()));
                        // Connected from the navigator: open the saved connection so the error is
                        // visible and a missing password can be filled in
                        if !this.form.show_connection_modal
                            && this.form.editing_connection_id.is_some()
                        {
                            this.show_connection_error_dialog();
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows the connection dialog with the already loaded form and the failure banner
    fn show_connection_error_dialog(&mut self) {
        self.form.active_field = Some(if self.form.form_password.is_empty() {
            FormField::Password
        } else {
            FormField::Database
        });
        self.form.field_cursor = usize::MAX;
        self.form.field_anchor = None;
        self.input.cursor_visible = true;
        self.form.show_password = false;
        self.form.form_history.clear();
        self.form.show_connection_modal = true;
    }

    /// True when the connection is open, whether active or parked in the background
    pub fn is_connection_live(&self, conn_id: &str) -> bool {
        self.connections
            .sessions
            .get(conn_id)
            .is_some_and(|s| s.driver.is_some())
    }

    pub(super) fn activate_live_connection(
        &mut self,
        conn_id: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.is_connection_live(conn_id) {
            return false;
        }
        self.connections.active_connection_id = Some(conn_id.to_owned());
        self.save_config();
        if self.navigator_filter.mode
            == super::navigator_filter::NavigatorFilterMode::TablesAndObjects
        {
            self.refresh_navigator_relations(cx);
        }
        true
    }

    pub fn disconnect_by_id(&mut self, conn_id: &str, cx: &mut Context<Self>) {
        let ids = self
            .tabs
            .iter()
            .filter(|t| t.connection_id.as_deref() == Some(conn_id))
            .map(|t| t.id)
            .collect();
        self.save_then(ids, AfterSave::Disconnect(conn_id.to_string()), cx);
    }
    pub(super) fn disconnect_by_id_now(&mut self, conn_id: &str) {
        disconnect_tabs_for_connection(&mut self.tabs, conn_id);
        if let Some(operation) = self
            .operations
            .active()
            .filter(|op| op.connection_id == conn_id)
            && let Some(control) = &operation.script_control
        {
            control.request_cancel();
        }
        if let Some(session) = self.connections.sessions.get_mut(conn_id) {
            session.driver = None;
            session.connection_config = None;
            session.metadata_generation = session.metadata_generation.wrapping_add(1);
        }
    }

    pub fn disconnect(&mut self) {
        if let Some(id) = self.connections.active_connection_id.clone() {
            self.disconnect_by_id_now(&id);
        }
    }

    pub fn refresh_connection(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = self.connections.active_connection_id.clone() else {
            return;
        };
        let ids = self
            .tabs
            .iter()
            .filter(|t| t.connection_id.as_deref() == Some(&owner))
            .map(|t| t.id)
            .collect();
        self.save_then(ids, AfterSave::RefreshConnection(owner), cx);
    }
    pub(super) fn refresh_connection_for(&mut self, owner: &str, cx: &mut Context<Self>) {
        let owner = owner.to_string();
        if self.form.is_connecting {
            return;
        }
        let Some(driver) = self.connections.session(&owner).driver.clone() else {
            return;
        };
        cx.notify();

        let fetch_driver = driver.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let rt = db_wire::get_runtime();
                    let timeout_duration = std::time::Duration::from_millis(15000);
                    rt.block_on(async {
                        tokio::time::timeout(
                            timeout_duration,
                            fetch_schema_metadata(fetch_driver.as_ref()),
                        )
                        .await
                        .unwrap_or_else(|_| Err("Refresh timed out".to_string()))
                    })
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                // Ignore a result after this specific connection was disconnected/replaced.
                if !this
                    .connections
                    .session(&owner)
                    .driver
                    .as_ref()
                    .is_some_and(|d| Arc::ptr_eq(d, &driver))
                {
                    return;
                }
                match result {
                    Ok(metadata)=>{
                        this.apply_schema_metadata_for(&owner, metadata, cx);
                        if this.connections.active_connection_id.as_deref() == Some(&owner)
                            && this.navigator_filter.mode
                                == super::navigator_filter::NavigatorFilterMode::TablesAndObjects
                        {
                            this.refresh_navigator_relations(cx);
                        }
                    },
                    Err(error)=>{
                        for tab in &mut this.tabs {
                            if tab.connection_id.as_deref()==Some(&owner) {
                                tab.current_result.last_error=Some(format!("Metadata refresh failed: {error}. Refresh again to update cached properties"));
                            }
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Replaces the cached tables, columns, constraints and indexes of the open connection
    fn apply_schema_metadata(&mut self, metadata: SchemaMetadata, cx: &mut Context<Self>) {
        if let Some(owner) = self.connections.active_connection_id.clone() {
            self.apply_schema_metadata_for(&owner, metadata, cx);
        }
    }
    fn apply_schema_metadata_for(
        &mut self,
        connection_id: &str,
        metadata: SchemaMetadata,
        cx: &mut Context<Self>,
    ) {
        let ticket = apply_metadata_to_session(&mut self.connections, connection_id, metadata);
        let owner = Some(connection_id);
        for tab in &mut self.tabs {
            if tab.connection_id.as_deref() == owner {
                tab.diagram.selected_edge = None;
                tab.diagram.selected_column = None;
                tab.diagram.pan = None;
            }
        }
        self.reload_schema_cache_in_background(connection_id.to_string(), ticket, cx);
    }

    /// Builds the autocomplete cache from the ticket's snapshot on the background
    /// executor (tens of milliseconds for a large schema) and swaps it in on
    /// completion, unless a newer refresh, a disconnect or a reconnect overtook it.
    /// An overtaken build still runs to the end; its result is simply dropped
    fn reload_schema_cache_in_background(
        &self,
        owner: String,
        ticket: SchemaBuildTicket,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let (ticket, built) = cx
                .background_executor()
                .spawn(async move {
                    let built = ticket.build();
                    (ticket, built)
                })
                .await;
            let _ = this.update(cx, |this, _cx| {
                finish_schema_build(&this.connections, &owner, &ticket, built);
            });
        })
        .detach();
    }

    pub fn open_new_connection_dialog(&mut self) {
        self.form.load(None, true);
        self.input.cursor_visible = true;
    }

    pub fn edit_saved_connection(&mut self, conn_id: Option<&str>) {
        self.form.invalidate();
        let target_conn = if let Some(id) = conn_id {
            self.connections
                .saved_connections
                .iter()
                .find(|c| c.id == id)
                .cloned()
        } else if let Some(ref id) = self.connections.active_connection_id {
            self.connections
                .saved_connections
                .iter()
                .find(|c| &c.id == id)
                .cloned()
        } else {
            self.connections.saved_connections.first().cloned()
        };

        if let Some(saved) = target_conn {
            self.form.load(Some(&saved), true);
            self.input.cursor_visible = true;
        } else {
            self.open_new_connection_dialog();
        }
    }

    pub fn connect_saved_by_id(&mut self, conn_id: &str, cx: &mut Context<Self>) {
        if self.form.is_connecting {
            return;
        }
        if self.connections.active().driver.is_some()
            && self.connections.active_connection_id.as_deref() == Some(conn_id)
        {
            self.connections.navigator_mut().nav_connection_expanded = true;
            return;
        }
        if self.activate_live_connection(conn_id, cx) {
            return;
        }
        if !self.load_connection_form(conn_id) {
            return;
        }
        self.connections.active_connection_id = Some(conn_id.to_string());
        self.connections.navigator_mut().nav_connection_expanded = true;
        self.connect_to_database(cx);
    }

    /// Fills the connection form from a saved connection; false when it does not exist
    fn load_connection_form(&mut self, conn_id: &str) -> bool {
        let Some(saved) = self
            .connections
            .saved_connections
            .iter()
            .find(|c| c.id == conn_id)
            .cloned()
        else {
            return false;
        };

        self.form.load(Some(&saved), false);
        let unavailable = if saved.password_unavailable {
            Some(
                "Saved password unavailable. Unlock the keychain and restart, or re-enter the password.",
            )
        } else if saved
            .client_identity
            .as_ref()
            .is_some_and(|identity| identity.password_unavailable)
        {
            Some(
                "Saved TLS client identity password unavailable. Unlock the keychain and restart, or re-enter the password.",
            )
        } else if saved.ssh.as_ref().is_some_and(|ssh| ssh.secret_unavailable) {
            Some(
                "Saved SSH secret unavailable. Unlock the keychain and restart, or re-enter the password or key passphrase.",
            )
        } else {
            None
        };
        if let Some(message) = unavailable {
            self.form.show_connection_modal = true;
            self.form.test_result = Some(Err(message.into()));
            return false;
        }
        true
    }

    pub fn delete_saved_connection(&mut self, conn_id: &str, cx: &mut Context<Self>) {
        let ids = self
            .tabs
            .iter()
            .filter(|t| t.connection_id.as_deref() == Some(conn_id))
            .map(|t| t.id)
            .collect();
        self.save_then(ids, AfterSave::DeleteConnection(conn_id.to_string()), cx);
    }
    pub(super) fn delete_saved_connection_now(&mut self, conn_id: &str) {
        self.disconnect_by_id_now(conn_id);
        self.connections
            .saved_connections
            .retain(|c| c.id != conn_id);
        self.connections.sessions.remove(conn_id);
        if self.connections.active_connection_id.as_deref() == Some(conn_id) {
            if self.connections.active().driver.is_some() {
                self.disconnect();
            }
            self.connections.active_connection_id = self
                .connections
                .saved_connections
                .first()
                .map(|c| c.id.clone());
        }
        self.save_config();
    }

    pub fn save_connection_form(&mut self) {
        let conn_id = self.form.editing_connection_id.clone().unwrap_or_else(|| {
            format!(
                "conn_{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
            )
        });

        let appearance = match self.form.build_appearance() {
            Ok(appearance) => appearance,
            Err(error) => {
                self.form.is_connecting = false;
                self.form.test_result = Some(Err(error));
                return;
            }
        };
        let config = match self.form.build_config() {
            Ok(config) => config,
            Err(error) => {
                self.form.is_connecting = false;
                self.form.test_result = Some(Err(error));
                return;
            }
        };

        let conn_name = if !self.form.form_name.trim().is_empty() {
            self.form.form_name.trim().to_string()
        } else {
            match config.driver {
                DbDriverKind::Sqlite => std::path::Path::new(&config.database)
                    .file_name()
                    .and_then(|f| f.to_str())
                    .unwrap_or(&config.database)
                    .to_string(),
                _ => {
                    if !config.database.is_empty() {
                        format!("{}-local", config.database)
                    } else {
                        format!("{:?}-conn", config.driver)
                    }
                }
            }
        };

        let saved = SavedConnection {
            id: conn_id.clone(),
            name: conn_name,
            driver: config.driver.name().to_string(),
            host: config.host.clone(),
            port: config.port,
            database: config.database.clone(),
            user: config.user.clone(),
            password: config.password.clone(),
            password_unavailable: config.password.is_none()
                && self
                    .connections
                    .saved_connections
                    .iter()
                    .any(|c| c.id == conn_id && c.password_unavailable),
            use_unix_socket: config.use_unix_socket,
            tls_enabled: config.tls_enabled,
            tls_ca_cert: config.tls_ca_cert.clone(),
            ssh: config.ssh_tunnel.as_ref().map(SavedSsh::from_config),
            client_identity: config
                .tls_client_identity
                .as_ref()
                .map(SavedClientIdentity::from_config),
            connect_timeout_secs: config.connect_timeout.as_secs() as u16,
            appearance,
            read_only: config.read_only,
            application_name: config.application_name.clone(),
        };

        if let Some(pos) = self
            .connections
            .saved_connections
            .iter()
            .position(|c| c.id == conn_id)
        {
            self.connections.saved_connections[pos] = saved;
        } else {
            self.connections.saved_connections.push(saved);
        }

        self.save_config();
        self.form.show_connection_modal = false;
    }
}

pub(super) const DISCONNECTED_STATUS: &str = "Session closed by disconnect";

fn disconnect_tabs_for_connection(tabs: &mut [TabState], conn_id: &str) {
    for tab in tabs {
        if tab.connection_id.as_deref() == Some(conn_id) {
            tab.tab_session.close();
            tab.tab_session = Arc::default();
            if let Some(session) = &mut tab.context_session {
                session.driver = None;
            }
            if let Some(c) = &mut tab.column_editor {
                c.source_driver = None;
            }
            tab.current_result.query_edit_driver = None;
            super::data_edit::clear_pending_edit_guard_error(tab);
            tab.set_transaction_state("Session closed");
            tab.script_status = Some(DISCONNECTED_STATUS.into());
        }
    }
}

/// Replaces the session's cached metadata and returns the ticket for rebuilding its
/// autocomplete cache; the ticket is taken after the generation bump so that only a
/// later bump can make it stale
fn apply_metadata_to_session(
    connections: &mut ConnectionManager,
    connection_id: &str,
    metadata: SchemaMetadata,
) -> SchemaBuildTicket {
    // MySQL columns carry no foreign key flag, only the foreign key list names them
    let foreign_keys: HashSet<_> = metadata
        .foreign_keys
        .iter()
        .map(|key| {
            (
                key.source_schema.as_str(),
                key.source_table.as_str(),
                key.source_column.as_str(),
            )
        })
        .collect();
    let mut col_map = HashMap::new();
    for (schema, table, mut cols) in metadata.columns {
        for column in &mut cols {
            column.is_foreign_key |=
                foreign_keys.contains(&(schema.as_str(), table.as_str(), column.name.as_str()));
        }
        col_map.insert((schema, table), cols);
    }
    connections.session_mut(connection_id).table_columns = Arc::new(col_map);

    let mut constr_map = HashMap::new();
    for (schema, table, cname, ctype) in metadata.constraints {
        constr_map
            .entry((schema, table))
            .or_insert_with(Vec::new)
            .push((cname, ctype));
    }
    connections.session_mut(connection_id).table_constraints = constr_map;

    let mut idx_map = HashMap::new();
    for (schema, table, iname) in metadata.indexes {
        idx_map
            .entry((schema, table))
            .or_insert_with(Vec::new)
            .push(iname);
    }
    connections.session_mut(connection_id).table_indexes = idx_map;

    connections.session_mut(connection_id).tables = metadata.tables;
    let session = connections.session_mut(connection_id);
    let mut tree = BTreeMap::<String, Vec<TableSummary>>::new();
    let mut properties = HashMap::new();
    let mut foreign_key_map: HashMap<_, Vec<_>> = HashMap::new();
    for key in &metadata.foreign_keys {
        foreign_key_map
            .entry((key.source_schema.clone(), key.source_table.clone()))
            .or_default()
            .push(key.clone());
    }
    let mut details: HashMap<_, _> = metadata
        .details
        .into_iter()
        .map(|(schema, table, details)| ((schema, table), details))
        .collect();
    for table in &session.tables {
        tree.entry(table.schema.clone())
            .or_default()
            .push(table.clone());
        let key = (table.schema.clone(), table.name.clone());
        let model = super::properties::model::TableProperties::new(
            session.kind,
            table.schema.clone(),
            table.name.clone(),
            session.table_columns.get(&key).cloned().unwrap_or_default(),
            session
                .table_constraints
                .get(&key)
                .cloned()
                .unwrap_or_default(),
            session.table_indexes.get(&key).cloned().unwrap_or_default(),
        )
        .with_metadata(
            details.remove(&key),
            metadata
                .states
                .get(&F::TableDetails)
                .and_then(MetadataState::message),
        )
        .with_states(
            metadata.states.clone(),
            foreign_key_map.remove(&key).unwrap_or_default(),
        );
        properties.insert(key, Arc::new(model));
    }
    let notices: Vec<_> = [F::Columns, F::ForeignKeys]
        .into_iter()
        .filter_map(|feature| {
            metadata
                .states
                .get(&feature)
                .and_then(MetadataState::message)
        })
        .collect();
    let notice = (!notices.is_empty()).then(|| notices.join(" · "));
    session.diagram = Arc::new(super::diagram_model::DiagramModel::build(
        &session.tables,
        &session.table_columns,
        metadata.foreign_keys,
        notice,
    ));
    session.schema_tree = Arc::new(tree);
    session.properties = properties;
    session.metadata_generation = session.metadata_generation.wrapping_add(1);
    SchemaBuildTicket::new(session)
}

/// What a background autocomplete build needs, snapshotted on the UI thread
struct SchemaBuildTicket {
    cache: Arc<sql_intel::SchemaCache>,
    generation: u64,
    tables: Vec<TableSummary>,
    columns: Arc<super::object_search::ColumnMap>,
}

impl SchemaBuildTicket {
    fn new(session: &ConnectionSession) -> Self {
        Self {
            cache: session.schema_cache.clone(),
            generation: session.metadata_generation,
            tables: session.tables.clone(),
            columns: session.table_columns.clone(),
        }
    }

    fn build(&self) -> anyhow::Result<sql_intel::DetachedSchema> {
        build_schema_cache(&self.tables, &self.columns)
    }

    fn is_current(&self, session: Option<&ConnectionSession>) -> bool {
        schema_build_is_current(session, &self.cache, self.generation)
    }
}

/// Builds an autocomplete cache holding these tables and columns, apart from the
/// shared one so that it can run off the UI thread
fn build_schema_cache(
    tables: &[TableSummary],
    columns: &super::object_search::ColumnMap,
) -> anyhow::Result<sql_intel::DetachedSchema> {
    sql_intel::SchemaCache::build_detached(
        tables.iter().map(|t| sql_intel::CachedTable {
            schema: &t.schema,
            table: &t.name,
            table_type: &t.table_type,
        }),
        columns.iter().flat_map(|((schema, table), cols)| {
            cols.iter().map(move |c| sql_intel::CachedColumn {
                schema,
                table,
                column: &c.name,
                data_type: c.data_type.display_name(),
                is_pk: c.is_primary_key,
            })
        }),
    )
}

/// Completes a background build on the UI thread: installs it only while the ticket
/// is still current, and returns whether it was installed (a failed build keeps the
/// previous cache and returns true, since the ticket was not overtaken)
fn finish_schema_build(
    connections: &ConnectionManager,
    owner: &str,
    ticket: &SchemaBuildTicket,
    built: anyhow::Result<sql_intel::DetachedSchema>,
) -> bool {
    if !ticket.is_current(connections.sessions.get(owner)) {
        return false;
    }
    install_schema_cache(&ticket.cache, built);
    true
}

/// Swaps a built schema into the shared cache; a failed build keeps the previous one
fn install_schema_cache(
    cache: &sql_intel::SchemaCache,
    built: anyhow::Result<sql_intel::DetachedSchema>,
) {
    match built {
        Ok(schema) => cache.install(schema),
        Err(error) => tracing::warn!(
            "Keeping the previous autocomplete schema; reloading it failed: {error:#}"
        ),
    }
}

/// Whether a cache build started for `cache` at metadata `generation` may still be
/// installed: the session is open, connected, still owns that cache (a reconnect
/// replaces it), and no newer metadata load or disconnect bumped the generation
fn schema_build_is_current(
    session: Option<&ConnectionSession>,
    cache: &Arc<sql_intel::SchemaCache>,
    generation: u64,
) -> bool {
    session.is_some_and(|s| {
        s.driver.is_some()
            && Arc::ptr_eq(&s.schema_cache, cache)
            && s.metadata_generation == generation
    })
}

#[cfg(test)]
mod metadata_tests {
    use super::fetch_schema_metadata;
    use crate::workspace::metadata_state::MetadataState;
    use db_wire::metadata::MetadataFeature as F;
    use db_wire::{DatabaseDriver, SqliteDriver};
    #[test]
    fn native_materialized_view_reaches_the_read_only_properties_metadata_pipeline() {
        let Ok(port) = std::env::var("FASTDB_TEST_PG_PORT") else {
            assert!(
                std::env::var_os("FASTDB_REQUIRE_DB_TESTS").is_none(),
                "FASTDB_REQUIRE_DB_TESTS is set but FASTDB_TEST_PG_PORT is not"
            );
            return;
        };
        db_wire::get_runtime().block_on(async {
            let config = db_wire::ConnectionConfig {
                driver: db_wire::DbDriverKind::Postgres,
                host: std::env::var("FASTDB_TEST_PG_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
                port: port.parse().unwrap(),
                user: std::env::var("FASTDB_TEST_PG_USER").unwrap_or_else(|_| "postgres".into()),
                password: std::env::var("FASTDB_TEST_PG_PASSWORD").ok(),
                database: "postgres".into(),
                use_unix_socket: false,
                ..Default::default()
            };
            let writer = db_wire::PostgresDriver::new(config.clone());
            let schema = format!("fastdb_app_mv_{}", std::process::id());
            writer.execute_schema_ddl(&format!("CREATE SCHEMA {schema}; CREATE MATERIALIZED VIEW {schema}.snapshot AS SELECT 1 AS id")).await.unwrap();
            let reader = db_wire::PostgresDriver::new(db_wire::ConnectionConfig { read_only: true, ..config });
            let result = fetch_schema_metadata(&reader).await;
            writer.execute_schema_ddl(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
            let metadata = result.unwrap();
            assert!(metadata.tables.iter().any(|t| t.schema == schema && t.name == "snapshot" && t.table_type == "MATERIALIZED VIEW"));
            assert!(metadata.columns.iter().any(|(s,t,c)| s == &schema && t == "snapshot" && c.len() == 1 && c[0].name == "id"));
            assert!(metadata.details.iter().any(|(s,t,d)| s == &schema && t == "snapshot" && d.ddl.as_ref().is_some_and(|sql| sql.contains("CREATE MATERIALIZED VIEW"))));
            assert_eq!(metadata.states.get(&F::TableDetails), Some(&MetadataState::Ready));
        });
    }
    #[test]
    fn table_discovery_survives_optional_failure_without_claiming_empty_metadata() {
        db_wire::get_runtime().block_on(async {
            let driver = SqliteDriver::new_memory();
            driver.execute_query("CREATE TABLE real_table (id INTEGER PRIMARY KEY)").await.unwrap();
            driver.execute_query("CREATE VIEW broken AS SELECT id FROM missing_relation").await.unwrap();
            let metadata=fetch_schema_metadata(&driver).await.unwrap();
            assert!(metadata.tables.iter().any(|t|t.name=="real_table"));
            assert!(matches!(metadata.states.get(&F::Columns),Some(MetadataState::Failed(error)) if error.contains("missing_relation")));
            assert!(metadata.columns.is_empty());
            assert_eq!(metadata.states.get(&F::Constraints),Some(&MetadataState::Ready));
            assert_eq!(metadata.constraints, vec![("main".into(), "real_table".into(), "PRIMARY KEY".into(), "PRIMARY KEY".into())]);
            assert_eq!(metadata.states.get(&F::Indexes),Some(&MetadataState::Ready));
            assert!(metadata.indexes.is_empty());
            assert_eq!(metadata.states.get(&F::ForeignKeys),Some(&MetadataState::Ready));
        });
    }

    #[test]
    fn disconnect_clears_stale_guard_banner_only_on_clean_matching_tabs() {
        let mut clean_target = crate::workspace::TabState::blank(1);
        clean_target.connection_id = Some("conn_a".into());
        clean_target.current_result.last_error =
            Some("Save or Cancel row edits before continuing".into());

        let mut dirty_target = crate::workspace::TabState::blank(2);
        dirty_target.connection_id = Some("conn_a".into());
        dirty_target
            .current_result
            .grid
            .stage(|changes| changes.set_cell(0, 0, None, Some("draft".into())));
        dirty_target.current_result.last_error =
            Some("Save or Cancel row edits before continuing".into());

        let mut unrelated_conn = crate::workspace::TabState::blank(3);
        unrelated_conn.connection_id = Some("conn_b".into());
        unrelated_conn.current_result.last_error =
            Some("Save or Cancel row edits before continuing".into());

        dirty_target.transaction_state = "In transaction".into();
        unrelated_conn.transaction_state = "In transaction".into();
        let mut tabs = [clean_target, dirty_target, unrelated_conn];
        super::disconnect_tabs_for_connection(&mut tabs, "conn_a");

        assert_eq!(tabs[0].current_result.last_error, None);
        assert_eq!(tabs[0].transaction_state, "Session closed");
        assert_eq!(
            tabs.each_ref().map(|tab| tab.lost_transaction),
            [false, true, false]
        );
        assert!(
            tabs[1].current_result.last_error.is_some(),
            "dirty matching tab keeps its guard banner"
        );
        assert!(tabs[2].current_result.last_error.is_some());
    }
}

#[cfg(test)]
mod schema_cache_load_tests {
    // Explicit imports: a glob would also bring the gpui `test` macro in scope, which
    // shadows the built-in `#[test]` and recurses
    use super::{
        ColumnMeta, SchemaMetadata, apply_metadata_to_session, build_schema_cache,
        finish_schema_build, install_schema_cache, schema_build_is_current,
    };
    use crate::workspace::connection_state::ConnectionSession;
    use std::collections::HashMap;
    use std::sync::Arc;

    #[test]
    fn loads_every_table_and_column_and_replaces_the_previous_schema() {
        let cache = sql_intel::SchemaCache::new().unwrap();
        cache.add_table("public", "stale", "BASE TABLE").unwrap();
        let tables = vec![db_wire::TableSummary {
            schema: "sales".into(),
            name: "orders".into(),
            table_type: "BASE TABLE".into(),
            estimated_rows: None,
        }];
        let mut id = ColumnMeta::new("id", db_wire::DataType::Int4);
        id.is_primary_key = true;
        let columns = HashMap::from([(
            ("sales".to_string(), "orders".to_string()),
            vec![id, ColumnMeta::new("total", db_wire::DataType::Numeric)],
        )]);

        install_schema_cache(&cache, build_schema_cache(&tables, &columns));

        assert_eq!(cache.search_tables("").unwrap(), vec!["orders"]);
        assert_eq!(
            cache.search_columns("orders", "").unwrap(),
            vec!["id", "total"]
        );
    }

    #[test]
    fn a_failed_build_keeps_the_previous_schema() {
        let cache = sql_intel::SchemaCache::new().unwrap();
        cache.add_table("public", "kept", "BASE TABLE").unwrap();
        install_schema_cache(&cache, Err(anyhow::anyhow!("build failed")));
        assert_eq!(cache.search_tables("").unwrap(), vec!["kept"]);
    }

    fn connected() -> ConnectionSession {
        ConnectionSession {
            driver: Some(Arc::new(db_wire::SqliteDriver::new_memory())),
            ..ConnectionSession::default()
        }
    }

    #[test]
    fn a_build_installs_only_into_the_session_and_generation_it_was_started_for() {
        let session = connected();
        let cache = session.schema_cache.clone();
        let generation = session.metadata_generation;
        assert!(schema_build_is_current(Some(&session), &cache, generation));

        // A newer refresh of the same connection started after this build
        let mut refreshed = connected();
        refreshed.schema_cache = cache.clone();
        refreshed.metadata_generation = generation.wrapping_add(1);
        assert!(!schema_build_is_current(
            Some(&refreshed),
            &cache,
            generation
        ));

        // The connection was disconnected (driver dropped, generation bumped)
        let mut disconnected = connected();
        disconnected.schema_cache = cache.clone();
        disconnected.driver = None;
        assert!(!schema_build_is_current(
            Some(&disconnected),
            &cache,
            generation
        ));

        // The connection was closed, or replaced by a reconnect with a new cache
        assert!(!schema_build_is_current(None, &cache, generation));
        let reconnected = connected();
        assert!(!schema_build_is_current(
            Some(&reconnected),
            &cache,
            generation
        ));
    }

    fn metadata(table: &str) -> SchemaMetadata {
        SchemaMetadata {
            tables: vec![db_wire::TableSummary {
                schema: "sales".into(),
                name: table.into(),
                table_type: "BASE TABLE".into(),
                estimated_rows: None,
            }],
            columns: vec![(
                "sales".into(),
                table.into(),
                vec![ColumnMeta::new("id", db_wire::DataType::Int4)],
            )],
            constraints: Vec::new(),
            indexes: Vec::new(),
            details: Vec::new(),
            states: Arc::default(),
            foreign_keys: Vec::new(),
        }
    }

    #[test]
    fn table_key_columns_include_foreign_keys_the_column_reader_did_not_flag() {
        let mut manager =
            crate::workspace::connection_state::ConnectionManager::new(Vec::new(), None);
        manager.sessions.insert("c".into(), connected());
        let mut loaded = metadata("lines");
        loaded.columns[0].2 = vec![
            ColumnMeta::new("line_no", db_wire::DataType::Int4).with_pk(true),
            ColumnMeta::new("order_no", db_wire::DataType::Int4),
            ColumnMeta::new("quantity", db_wire::DataType::Int4),
        ];
        // MySQL reports foreign keys only through this list
        loaded.foreign_keys = vec![db_wire::ForeignKey {
            name: "lines_order".into(),
            source_schema: "sales".into(),
            source_table: "lines".into(),
            source_column: "order_no".into(),
            target_schema: "sales".into(),
            target_table: "orders".into(),
            target_column: "order_no".into(),
        }];
        apply_metadata_to_session(&mut manager, "c", loaded);

        let session = manager.session("c");
        let keys = session.key_columns("sales", "lines").unwrap();
        let right_aligned: Vec<_> = session.table_columns[&("sales".into(), "lines".into())]
            .iter()
            .map(|column| ui_grid::is_right_aligned(column, &keys))
            .collect();
        assert_eq!(right_aligned, [false, false, true]);
        assert!(session.key_columns("sales", "absent").is_none());
    }

    #[test]
    fn finishing_a_build_installs_only_for_a_current_ticket() {
        let mut manager =
            crate::workspace::connection_state::ConnectionManager::new(Vec::new(), None);
        manager.sessions.insert("c".into(), connected());
        let stale = apply_metadata_to_session(&mut manager, "c", metadata("orders"));
        let current = apply_metadata_to_session(&mut manager, "c", metadata("invoices"));
        let cache = manager.session("c").schema_cache.clone();
        cache.add_table("public", "before", "BASE TABLE").unwrap();

        // An overtaken build leaves the cache untouched
        assert!(!finish_schema_build(&manager, "c", &stale, stale.build()));
        assert_eq!(cache.search_tables("").unwrap(), vec!["before"]);

        // A failed build of the current ticket keeps the previous cache
        assert!(finish_schema_build(
            &manager,
            "c",
            &current,
            Err(anyhow::anyhow!("build failed"))
        ));
        assert_eq!(cache.search_tables("").unwrap(), vec!["before"]);

        // The current ticket replaces it
        assert!(finish_schema_build(
            &manager,
            "c",
            &current,
            current.build()
        ));
        assert_eq!(cache.search_tables("").unwrap(), vec!["invoices"]);
    }

    #[test]
    fn applying_metadata_yields_a_current_ticket_that_fills_the_cache() {
        let mut manager =
            crate::workspace::connection_state::ConnectionManager::new(Vec::new(), None);
        manager.sessions.insert("c".into(), connected());

        let ticket = apply_metadata_to_session(&mut manager, "c", metadata("orders"));

        // The ticket is taken after the generation bump, so it is not already stale
        assert!(ticket.is_current(manager.sessions.get("c")));
        install_schema_cache(&ticket.cache, ticket.build());
        let cache = manager.session("c").schema_cache.clone();
        assert_eq!(cache.search_tables("").unwrap(), vec!["orders"]);
        assert_eq!(cache.search_columns("orders", "").unwrap(), vec!["id"]);

        // A later refresh overtakes the first ticket
        let second = apply_metadata_to_session(&mut manager, "c", metadata("invoices"));
        assert!(!ticket.is_current(manager.sessions.get("c")));
        assert!(second.is_current(manager.sessions.get("c")));
        install_schema_cache(&second.cache, second.build());
        assert_eq!(cache.search_tables("").unwrap(), vec!["invoices"]);
    }
}
