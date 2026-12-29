//! Сессия Telegram в зашифрованном файле.
//!
//! Файл сессии даёт полный доступ к аккаунту, поэтому на диск он попадает только
//! зашифрованным (XChaCha20-Poly1305). Сохраняем лишь то, без чего пришлось бы
//! входить заново: ключи дата-центров и собственный профиль. Остальное живёт в памяти.

use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use grammers_session::types::{
    ChannelState, DcOption, PeerId, PeerInfo, UpdateState, UpdatesState,
};
use grammers_session::{BoxFuture, Session, SessionData};
use serde::{Deserialize, Serialize};

const NONCE_LEN: usize = 24;

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("SESSION_KEY должен состоять из 64 шестнадцатеричных символов")]
    BadKey,
    #[error("не удалось расшифровать файл сессии: SESSION_KEY не подходит или файл повреждён")]
    Decrypt,
    #[error("не удалось зашифровать сессию")]
    Encrypt,
    #[error("файл сессии: {0}")]
    Io(#[from] std::io::Error),
    #[error("содержимое сессии: {0}")]
    Format(#[from] serde_json::Error),
}

#[derive(Serialize, Deserialize)]
struct Saved {
    home_dc: i32,
    dc_options: Vec<DcOption>,
    me: Option<PeerInfo>,
}

pub struct EncryptedSession {
    data: Mutex<SessionData>,
    cipher: XChaCha20Poly1305,
    path: PathBuf,
}

impl EncryptedSession {
    /// Открывает сессию. Если файла ещё нет, начинает пустую.
    pub fn open(path: impl Into<PathBuf>, key_hex: &str) -> Result<Self, SessionError> {
        let path = path.into();
        let mut key = [0u8; 32];
        hex::decode_to_slice(key_hex.trim(), &mut key).map_err(|_| SessionError::BadKey)?;
        let cipher = XChaCha20Poly1305::new(&key.into());

        let mut data = SessionData::default();
        match fs::read(&path) {
            Ok(bytes) => {
                let saved = decrypt(&cipher, &bytes)?;
                data.home_dc = saved.home_dc;
                data.dc_options
                    .extend(saved.dc_options.into_iter().map(|dc| (dc.id, dc)));
                data.peer_infos
                    .extend(saved.me.into_iter().map(|me| (me.id(), me)));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }

        Ok(Self {
            data: Mutex::new(data),
            cipher,
            path,
        })
    }

    fn data(&self) -> MutexGuard<'_, SessionData> {
        // Паника под замком не оставляет данные наполовину изменёнными.
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, data: &SessionData) -> Result<(), SessionError> {
        let plain = serde_json::to_vec(&Saved {
            home_dc: data.home_dc,
            dc_options: data.dc_options.values().cloned().collect(),
            me: find_self(data),
        })?;
        let nonce: [u8; NONCE_LEN] = rand::random();
        let sealed = self
            .cipher
            .encrypt(&XNonce::from(nonce), plain.as_slice())
            .map_err(|_| SessionError::Encrypt)?;
        write_private(&self.path, &[&nonce, sealed.as_slice()])?;
        Ok(())
    }
}

fn decrypt(cipher: &XChaCha20Poly1305, bytes: &[u8]) -> Result<Saved, SessionError> {
    let (nonce, sealed) = bytes
        .split_first_chunk::<NONCE_LEN>()
        .ok_or(SessionError::Decrypt)?;
    let plain = cipher
        .decrypt(&XNonce::from(*nonce), sealed)
        .map_err(|_| SessionError::Decrypt)?;
    Ok(serde_json::from_slice(&plain)?)
}

/// Пишет рядом и переименовывает, чтобы сбой посреди записи не испортил рабочую сессию.
fn write_private(path: &Path, parts: &[&[u8]]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    for part in parts {
        file.write_all(part)?;
    }
    file.sync_all()?;
    fs::rename(&tmp, path)
}

fn is_self(peer: &PeerInfo) -> bool {
    matches!(
        peer,
        PeerInfo::User {
            is_self: Some(true),
            ..
        }
    )
}

fn find_self(data: &SessionData) -> Option<PeerInfo> {
    data.peer_infos.values().find(|p| is_self(p)).cloned()
}

impl Session for EncryptedSession {
    type Error = SessionError;

    fn home_dc_id(&self) -> Result<i32, SessionError> {
        Ok(self.data().home_dc)
    }

    fn set_home_dc_id(&self, dc_id: i32) -> BoxFuture<'_, Result<(), SessionError>> {
        Box::pin(async move {
            let mut data = self.data();
            data.home_dc = dc_id;
            self.save(&data)
        })
    }

    fn dc_option(&self, dc_id: i32) -> Result<Option<DcOption>, SessionError> {
        Ok(self.data().dc_options.get(&dc_id).cloned())
    }

    fn set_dc_option(&self, dc_option: &DcOption) -> BoxFuture<'_, Result<(), SessionError>> {
        let dc_option = dc_option.clone();
        Box::pin(async move {
            let mut data = self.data();
            data.dc_options.insert(dc_option.id, dc_option);
            self.save(&data)
        })
    }

    fn peer(&self, peer: PeerId) -> BoxFuture<'_, Result<Option<PeerInfo>, SessionError>> {
        Box::pin(async move {
            let data = self.data();
            Ok(if peer == PeerId::self_user() {
                find_self(&data)
            } else {
                data.peer_infos.get(&peer).cloned()
            })
        })
    }

    fn cache_peer(&self, peer: PeerInfo) -> BoxFuture<'_, Result<(), SessionError>> {
        Box::pin(async move {
            let mut data = self.data();
            let before = find_self(&data);
            data.peer_infos
                .entry(peer.id())
                .or_insert_with(|| peer.clone())
                .extend_info(&peer);
            // Каналы приходят сотнями при каждом обходе, ради них файл не трогаем.
            if find_self(&data) != before {
                self.save(&data)?;
            }
            Ok(())
        })
    }

    fn updates_state(&self) -> BoxFuture<'_, Result<UpdatesState, SessionError>> {
        Box::pin(async move { Ok(self.data().updates_state.clone()) })
    }

    fn set_update_state(&self, update: UpdateState) -> BoxFuture<'_, Result<(), SessionError>> {
        Box::pin(async move {
            let state = &mut self.data().updates_state;
            match update {
                UpdateState::All(all) => *state = all,
                UpdateState::Primary { pts, date, seq } => {
                    (state.pts, state.date, state.seq) = (pts, date, seq);
                }
                UpdateState::Secondary { qts } => state.qts = qts,
                UpdateState::Channel { id, pts } => {
                    state.channels.retain(|c| c.id != id);
                    state.channels.push(ChannelState { id, pts });
                }
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    const KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

    fn me() -> PeerInfo {
        PeerInfo::User {
            id: 42,
            auth: None,
            bot: Some(false),
            is_self: Some(true),
        }
    }

    #[tokio::test]
    async fn login_survives_restart_and_is_not_readable_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tg.session");

        let session = EncryptedSession::open(&path, KEY).unwrap();
        let mut dc = session.dc_option(2).unwrap().unwrap();
        dc.auth_key = Some([0xAB; 256]);
        session.set_dc_option(&dc).await.unwrap();
        session.set_home_dc_id(4).await.unwrap();
        session.cache_peer(me()).await.unwrap();

        let reopened = EncryptedSession::open(&path, KEY).unwrap();
        assert_eq!(reopened.home_dc_id().unwrap(), 4);
        assert_eq!(reopened.dc_option(2).unwrap(), Some(dc));
        assert_eq!(
            reopened.peer(PeerId::self_user()).await.unwrap(),
            Some(me())
        );

        let raw = fs::read(&path).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("abababab"));
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[tokio::test]
    async fn wrong_key_is_an_error_and_keeps_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tg.session");
        let session = EncryptedSession::open(&path, KEY).unwrap();
        session.set_home_dc_id(4).await.unwrap();
        let before = fs::read(&path).unwrap();

        let result = EncryptedSession::open(&path, &"ff".repeat(32));
        assert!(matches!(result, Err(SessionError::Decrypt)));
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn short_key_is_rejected() {
        let result = EncryptedSession::open("/nonexistent/x.session", "abcd");
        assert!(matches!(result, Err(SessionError::BadKey)));
    }
}
