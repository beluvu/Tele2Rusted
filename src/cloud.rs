use crate::{
    Index,
    vault::{Vault, random},
};
use anyhow::{Context, Result, anyhow, ensure};
use grammers_client::{Client, SignInError, message::InputMessage, peer::Peer, tl};
use grammers_mtsender::SenderPool;
use grammers_session::{
    Session, SessionData,
    storages::MemorySession,
    types::{DcOption, PeerRef},
};
use std::{path::Path, sync::Arc};
use zeroize::Zeroizing;

const MARK: &str = "Tele2RustedIndexV1";
const NAME: &str = "Tele2Rusted";
const LIMIT: usize = 32 * 1024 * 1024;
pub const CHUNK: usize = 8 * 1024 * 1024;
pub fn secret(label: &str) -> Result<Zeroizing<String>> {
    Ok(Zeroizing::new(rpassword::prompt_password(label)?))
}

async fn login(
    path: &Path,
    password: &str,
    gui: Option<&crate::bridge::Login>,
) -> Result<(Client, Option<Vec<u8>>)> {
    let mut data = SessionData::default();
    let saved = path.try_exists()?;
    let api: i32 = if saved {
        let bytes = std::fs::read(path)?;
        let raw = Zeroizing::new(Vault::from_header(password, &bytes)?.open(b"session", &bytes)?);
        let (id, dc): (i32, DcOption) = serde_json::from_slice(&raw)?;
        data.home_dc = dc.id;
        data.dc_options.insert(dc.id, dc);
        id
    } else if let Some(g) = gui {
        g.api
    } else {
        secret("Telegram API ID: ")?.trim().parse()?
    };
    let session = Arc::new(MemorySession::from(data));
    let SenderPool {
        runner,
        handle,
        mut updates,
    } = SenderPool::new(session.clone(), api);
    tokio::spawn(runner.run());
    let c = Client::new(handle);
    if !c.is_authorized().await? {
        ensure!(
            !saved,
            "Session revoked. Move session.bin aside and sign in again."
        );
        let hash = if let Some(g) = gui {
            g.hash.clone()
        } else {
            secret("API hash: ")?
        };
        if let Some(g) = gui.filter(|g| g.qr) {
            crate::qr::authorize(&c, &session, api, &hash, g, &mut updates).await?;
        } else {
            let phone = if let Some(g) = gui {
                g.phone.clone()
            } else {
                secret("Phone (+...): ")?
            };
            let token = c.request_login_code(phone.trim(), hash.trim()).await?;
            let code = if let Some(g) = gui {
                g.ask(crate::bridge::Step::Code).await?
            } else {
                secret("Login code: ")?
            };
            match c.sign_in(&token, code.trim()).await {
                Err(SignInError::PasswordRequired(t)) => {
                    let pw = if let Some(g) = gui {
                        g.ask(crate::bridge::Step::Password).await?
                    } else {
                        secret("Telegram 2FA: ")?
                    };
                    c.check_password(t, pw.as_str()).await?;
                }
                Err(e) => return Err(e.into()),
                Ok(_) => {}
            }
        }
    }
    if !saved {
        ensure!(c.is_authorized().await?, "Not authorized");
        let dc = session.dc_option(session.home_dc_id()?)?.context("No DC")?;
        let raw = Zeroizing::new(serde_json::to_vec(&(api, dc))?);
        let bytes = Vault::new(password, random())?.seal(b"session", &raw)?;
        return Ok((c, Some(bytes)));
    }
    Ok((c, None))
}

// Only persist a fresh session once the passphrase has unlocked the remote disk.
fn save_session(path: &Path, pending: Option<Vec<u8>>) -> Result<()> {
    use std::io::Write;
    if let Some(bytes) = pending {
        let mut f = std::fs::File::create_new(path)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
    }
    Ok(())
}
async fn find(c: &Client) -> Result<Option<PeerRef>> {
    let mut dialogs = c.iter_dialogs();
    let mut found = None;
    while let Some(d) = dialogs.next().await? {
        if let Peer::Channel(ch) = d.peer()
            && ch.raw.title == NAME
            && ch.raw.creator
        {
            ensure!(
                found.is_none()
                    && ch.usernames().is_empty()
                    && ch.username().is_none()
                    && !ch.raw.has_link,
                "Need one private, unlinked Tele2Rusted channel"
            );
            found = Some(
                ch.to_ref()
                    .await
                    .map_err(|_| anyhow!("Channel lookup failed"))?
                    .context("Missing channel")?,
            );
        }
    }
    Ok(found)
}

struct Remote {
    c: Client,
    p: PeerRef,
}
impl Remote {
    async fn head(&self) -> Result<Option<i32>> {
        let mut it = self.c.iter_messages(self.p);
        while let Some(m) = it.next().await? {
            if m.text() == MARK {
                return Ok(Some(m.id()));
            }
        }
        Ok(None)
    }
    async fn download(&self, id: i32) -> Result<Vec<u8>> {
        let m = self
            .c
            .get_messages_by_id(self.p, &[id])
            .await?
            .into_iter()
            .flatten()
            .next()
            .context("Missing message")?;
        let media = m.media().context("Missing document")?;
        let mut it = self.c.iter_download(&media);
        let mut bytes = Vec::new();
        while let Some(block) = it.next().await? {
            ensure!(bytes.len() + block.len() <= LIMIT, "Oversized object");
            bytes.extend(block)
        }
        Ok(bytes)
    }
    async fn send(&self, bytes: Vec<u8>, caption: &str) -> Result<i32> {
        ensure!(bytes.len() <= LIMIT, "Index too large");
        let file = self
            .c
            .upload_stream(
                &mut bytes.as_slice(),
                bytes.len(),
                format!("{:032x}.bin", u128::from_le_bytes(random())),
            )
            .await?;
        Ok(self
            .c
            .send_message(
                self.p,
                InputMessage::new()
                    .text(caption)
                    .document(file)
                    .silent(true),
            )
            .await?
            .id())
    }
}
enum Backend {
    Telegram(Remote),
    #[cfg(test)]
    Memory(std::sync::Mutex<Vec<(String, Vec<u8>)>>),
}
impl Backend {
    async fn head(&self) -> Result<Option<i32>> {
        match self {
            Self::Telegram(r) => r.head().await,
            #[cfg(test)]
            Self::Memory(v) => Ok(v
                .lock()
                .unwrap()
                .iter()
                .rposition(|(s, _)| s == MARK)
                .map(|i| i as i32 + 1)),
        }
    }
    async fn send(&self, data: Vec<u8>, name: &str) -> Result<i32> {
        match self {
            Self::Telegram(r) => r.send(data, name).await,
            #[cfg(test)]
            Self::Memory(v) => {
                let mut items = v.lock().unwrap();
                items.push((name.into(), data));
                Ok(items.len() as i32)
            }
        }
    }
    async fn download(&self, id: i32) -> Result<Vec<u8>> {
        match self {
            Self::Telegram(r) => r.download(id).await,
            #[cfg(test)]
            Self::Memory(v) => Ok(v.lock().unwrap()[id as usize - 1].1.clone()),
        }
    }
}
#[cfg(test)]
impl Cloud {
    pub async fn mock() -> Self {
        let cloud = Self {
            remote: Backend::Memory(Default::default()),
            vault: Vault::new("local-test", random()).unwrap(),
        };
        assert_eq!(cloud.commit(&Index::default(), None).await.unwrap(), 1);
        cloud
    }
}
pub struct Cloud {
    remote: Backend,
    vault: Vault,
}
impl Cloud {
    pub async fn connect(
        path: &Path,
        init: bool,
        snapshot: Option<i32>,
        history: bool,
        gui: Option<&crate::bridge::Login>,
    ) -> Result<(Self, Index, i32)> {
        let pass = if let Some(g) = gui {
            g.pass.clone()
        } else {
            secret("Disk passphrase (12+ characters): ")?
        };
        ensure!(pass.chars().count() >= 12, "Use a longer passphrase");
        if gui.is_none() && (init || !path.try_exists()?) {
            ensure!(
                pass == secret("Repeat disk passphrase: ")?,
                "Passwords differ"
            )
        }
        let (c, pending) = login(path, &pass, gui).await?;
        if let Some(g) = gui {
            g.emit(crate::bridge::Event::Progress(
                "Поиск закрытого канала…".into(),
            ))
        }
        let mut p = find(&c).await?;
        let mut init = init;
        if p.is_none()
            && let Some(g) = gui
        {
            g.ask(crate::bridge::Step::Create).await?;
            init = true;
        }
        if p.is_none() && init {
            c.invoke(&tl::functions::channels::CreateChannel {
                broadcast: true,
                megagroup: false,
                for_import: false,
                forum: false,
                title: NAME.into(),
                about: "Encrypted disk. Keep private.".into(),
                geo_point: None,
                address: None,
                ttl_period: None,
            })
            .await?;
            p = find(&c).await?;
        }
        let remote = Remote {
            c,
            p: p.context("No private Tele2Rusted channel. Run init first.")?,
        };
        if history {
            let mut it = remote.c.iter_messages(remote.p);
            let mut count = 0;
            while let Some(m) = it.next().await? {
                if m.text() == MARK {
                    println!("{}  {}", m.id(), m.date());
                    count += 1;
                    if count == 50 {
                        break;
                    }
                }
            }
        }
        let head = match snapshot {
            Some(id) => Some(id),
            None => remote.head().await?,
        };
        if !init
            && head.is_none()
            && let Some(g) = gui
        {
            g.ask(crate::bridge::Step::Create).await?;
            init = true
        }
        if init {
            ensure!(head.is_none(), "Already initialized");
            ensure!(
                remote
                    .c
                    .iter_messages(remote.p)
                    .next()
                    .await?
                    .is_none_or(|m| m.media().is_none() && m.text().is_empty()),
                "Channel is not empty"
            );
            let cloud = Self {
                remote: Backend::Telegram(remote),
                vault: Vault::new(&pass, random())?,
            };
            let index = Index::default();
            let id = cloud.commit(&index, None).await?;
            save_session(path, pending)?;
            return Ok((cloud, index, id));
        }
        let id = head.context("Index missing")?;
        let b = remote.download(id).await?;
        let vault = Vault::from_header(&pass, &b)?;
        let index = serde_json::from_slice(&vault.open(b"index-v1", &b)?)?;
        save_session(path, pending)?;
        Ok((
            Self {
                remote: Backend::Telegram(remote),
                vault,
            },
            index,
            id,
        ))
    }
    pub async fn revision(&self, id: Option<i32>) -> Result<(Index, i32)> {
        let id = match id {
            Some(n) => n,
            None => self.remote.head().await?.context("Index missing")?,
        };
        let b = self.remote.download(id).await?;
        Ok((
            serde_json::from_slice(&self.vault.open(b"index-v1", &b)?)?,
            id,
        ))
    }
    pub async fn versions(&self) -> Result<Vec<(i32, String)>> {
        match &self.remote {
            Backend::Telegram(r) => {
                let mut it = r.c.iter_messages(r.p);
                let mut rows = Vec::new();
                while let Some(m) = it.next().await? {
                    if m.text() == MARK {
                        rows.push((m.id(), m.date().to_string()));
                        if rows.len() == 50 {
                            break;
                        }
                    }
                }
                Ok(rows)
            }
            #[cfg(test)]
            Backend::Memory(_) => Ok(vec![]),
        }
    }
    pub async fn sign_out(&self) -> Result<()> {
        match &self.remote {
            Backend::Telegram(r) => {
                r.c.sign_out().await?;
            }
            #[cfg(test)]
            Backend::Memory(_) => {}
        }
        Ok(())
    }
    pub async fn commit(&self, index: &Index, base: Option<i32>) -> Result<i32> {
        let bytes = self.vault.seal(b"index-v1", &serde_json::to_vec(index)?)?;
        ensure!(
            self.remote.head().await? == base,
            "Remote changed. Restart the mount."
        );
        self.remote.send(bytes, MARK).await
    }
    pub async fn put(&self, bytes: &[u8]) -> Result<Part> {
        let tag = random();
        let id = self.remote.send(self.vault.seal(&tag, bytes)?, "").await?;
        Ok(Part { tag, id })
    }
    pub async fn get(&self, part: &Part) -> Result<Vec<u8>> {
        self.vault
            .open(&part.tag, &self.remote.download(part.id).await?)
    }
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Part {
    tag: [u8; 32],
    id: i32,
}
