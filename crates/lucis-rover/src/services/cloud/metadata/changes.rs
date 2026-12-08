use serde::{Deserialize, Serialize};

use super::super::Conn;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Save {
        previous: Option<Conn>,
        connection: Conn,
    },
    Remove {
        connection: Conn,
    },
}

impl Change {
    pub fn connection(&self) -> &Conn {
        match self {
            Self::Save { connection, .. } | Self::Remove { connection } => connection,
        }
    }

    pub fn previous(&self) -> Option<&Conn> {
        match self {
            Self::Save { previous, .. } => previous.as_ref(),
            Self::Remove { connection } => Some(connection),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Receipt {
    Saved,
    Deleted,
    Unchanged,
    Unconfirmed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeRecord {
    pub change: Change,
    pub receipt: Option<Receipt>,
    #[serde(default)]
    pub settled: bool,
}

impl ChangeRecord {
    pub(super) fn validate(&self, conns: &[Conn]) -> Result<(), String> {
        let valid_receipt = matches!(
            (&self.change, self.receipt),
            (_, None | Some(Receipt::Unchanged | Receipt::Unconfirmed))
                | (Change::Save { .. }, Some(Receipt::Saved))
                | (Change::Remove { .. }, Some(Receipt::Deleted))
        );
        if !valid_receipt
            || self.settled && matches!(self.receipt, None | Some(Receipt::Unconfirmed))
        {
            return Err(
                "cloud.json contains an invalid configuration receipt. The existing file was kept."
                    .into(),
            );
        }
        let connection = self.change.connection();
        if let Change::Save {
            previous: Some(previous),
            ..
        } = &self.change
            && (previous.id != connection.id || previous.kind != connection.kind)
        {
            return Err(
                "cloud.json contains an inconsistent configuration change. The existing file was kept."
                    .into(),
            );
        }
        if !self.settled
            && conns.iter().find(|conn| conn.id == connection.id) != self.change.previous()
        {
            return Err(
                "cloud.json configuration intent does not match its saved connection. The existing file was kept."
                    .into(),
            );
        }
        Ok(())
    }
}
