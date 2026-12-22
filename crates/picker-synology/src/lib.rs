//! Read-only client for the unofficial Synology Photos API.
//!
//! M3 fills this in: `SYNO.API.Auth` login, `SYNO.Foto.Browse.Item` listing, album items for the
//! answer key, and thumbnails as the first `PreviewSource`. Nothing here may write to the NAS.
//!
//! The API is unofficial and can change with a DSM update, so every caller must fall back to the
//! file-based path when a call fails.

/// Which Synology Photos space a request targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Space {
    /// The account's own library (`SYNO.Foto`).
    Personal,
    /// The shared space (`SYNO.FotoTeam`).
    Shared,
}
