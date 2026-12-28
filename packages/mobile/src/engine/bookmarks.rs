use super::Engine;
use crate::request::Request;
use anyhow::{Context, Result, ensure};
use removent_client::{
    connection::ConnectionRequest,
    saved::{SavedConnection, SavedConnections},
};
use serde_json::{Value, json};

impl Engine {
    pub(super) fn request_with_credentials(
        &self,
        request: &Request,
        credential_id: Option<&str>,
    ) -> Result<ConnectionRequest> {
        let mut connection = request.connection()?;
        if let Some(id) = credential_id {
            ensure!(
                connection.password.is_empty(),
                "Choose either a saved or a new password"
            );
            let saved = SavedConnections::load(&self.shared.paths)?;
            let entry = saved
                .all()
                .iter()
                .find(|entry| entry.id == id)
                .context("Saved connection was removed")?;
            ensure!(
                same_credential_scope(entry, &connection),
                "The computer or account changed. Enter its password again."
            );
            connection.password = removent_client::keychain::load(
                entry
                    .credential_account()
                    .context("Saved password unavailable; enter it again")?,
            )?
            .context("Saved password unavailable; enter it again")?;
        }
        Ok(connection)
    }

    pub(super) fn save_connection(
        &self,
        request: &Request,
        name: String,
        id: Option<String>,
        credential_id: Option<String>,
        insert_only: bool,
    ) -> Result<Value> {
        ensure!(name.len() <= 256, "Name is too long");
        ensure!(
            !insert_only || id.is_none(),
            "Cannot insert an existing bookmark ID"
        );
        ensure!(
            credential_id.is_none() || credential_id == id,
            "Saved credentials must belong to this bookmark"
        );
        let request = self.request_with_credentials(request, credential_id.as_deref())?;
        ensure!(
            request.pairing_code.is_none(),
            "Connection codes are temporary and cannot be saved"
        );
        let mut entry = SavedConnection::from_request(&request, name);
        entry.id = id.unwrap_or_default();
        let mut store = SavedConnections::load(&self.shared.paths)?;
        let entry = if insert_only {
            let (entry, inserted) = store.insert_with_password(entry, &request.password)?;
            if !inserted {
                return Ok(json!({"existing_id": entry.id}));
            }
            entry
        } else {
            store.save_with_password(entry, &request.password)?
        };
        Ok(serde_json::to_value(entry)?)
    }
}

pub(super) fn same_credential_scope(entry: &SavedConnection, request: &ConnectionRequest) -> bool {
    entry.protocol == request.protocol
        && entry.address() == request.address
        && entry.username == request.username
        && entry.domain == request.domain
        && entry.relay == request.relay
}
