use super::bridge::{Event, Login, Step};
use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use grammers_client::{Client, client::PasswordToken, tl};
use grammers_session::{Session, storages::MemorySession, updates::UpdatesLike};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc::Receiver;

pub async fn authorize(
    c: &Client,
    session: &MemorySession,
    id: i32,
    hash: &str,
    gui: &Login,
    updates: &mut Receiver<UpdatesLike>,
) -> Result<()> {
    use tl::enums::auth::LoginToken as T;
    let req = tl::functions::auth::ExportLoginToken {
        api_id: id,
        api_hash: hash.to_owned(),
        except_ids: vec![],
    };
    for _ in 0..10 {
        let mut answer = c.invoke(&req).await;
        if let Ok(T::MigrateTo(m)) = answer {
            session.set_home_dc_id(m.dc_id).await?;
            answer = c
                .invoke(&tl::functions::auth::ImportLoginToken { token: m.token })
                .await;
        }
        match answer {
            Ok(T::Success(_)) => return Ok(()),
            Err(e) if e.is("SESSION_PASSWORD_NEEDED") => {
                let token = PasswordToken::new(
                    c.invoke(&tl::functions::account::GetPassword {})
                        .await?
                        .into(),
                );
                let pw = gui.ask(Step::Password).await?;
                c.check_password(token, pw.as_str()).await?;
                return Ok(());
            }
            Ok(T::Token(t)) => {
                let url = format!("tg://login?token={}", URL_SAFE_NO_PAD.encode(t.token));
                let qr = qrcode::QrCode::new(url.as_bytes())?;
                gui.emit(Event::Qr(
                    qr.width(),
                    qr.to_colors()
                        .iter()
                        .map(|x| *x == qrcode::Color::Dark)
                        .collect(),
                ));
                let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
                let wait = Duration::from_secs((t.expires as u64).saturating_sub(now).clamp(1, 60));
                if let Ok(result) = tokio::time::timeout(wait, async {
                    loop {
                        use tl::enums::{Update, Updates};
                        let signaled = match updates.recv().await.context("Disconnected")? {
                            UpdatesLike::Updates(Updates::UpdateShort(s)) => {
                                matches!(s.update, Update::LoginToken)
                            }
                            UpdatesLike::Updates(Updates::Combined(s)) => {
                                s.updates.iter().any(|u| matches!(u, Update::LoginToken))
                            }
                            UpdatesLike::Updates(Updates::Updates(s)) => {
                                s.updates.iter().any(|u| matches!(u, Update::LoginToken))
                            }
                            _ => false,
                        };
                        if signaled {
                            return Ok::<(), anyhow::Error>(());
                        }
                    }
                })
                .await
                {
                    result?;
                }
            }
            Err(e) => return Err(e.into()),
            _ => bail!("QR migration failed"),
        }
    }
    bail!("QR expired")
}
