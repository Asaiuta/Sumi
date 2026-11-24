//! Credentials are consumed by the application; UI retains only an opaque challenge.
use anyhow::Result;
use serde::Deserialize;
use sumi_app::application::{
    AppServices,
    accounts::{
        AccountSnapshot,
        login::{LoginResult, QrLoginChallenge},
    },
    jobs::Cancellation,
};
#[derive(Clone, Deserialize)]
pub struct Account {
    pub user_id: u64,
    pub nickname: Option<String>,
    pub avatar_url: Option<String>,
    pub has_cookie: bool,
}
#[derive(Default, Deserialize)]
pub struct Accounts {
    pub revision: u64,
    pub accounts: Vec<Account>,
    pub active_user_id: Option<u64>,
}
impl Accounts {
    pub fn active(&self) -> Option<&Account> {
        self.accounts
            .iter()
            .find(|a| Some(a.user_id) == self.active_user_id && a.has_cookie)
    }
}
#[derive(Clone, Copy, Default)]
pub struct Counts {
    pub playlists: u64,
    pub albums: u64,
    pub artists: u64,
}
pub enum Job {
    Accounts,
    Summary(u64),
    Create,
    Poll(QrLoginChallenge),
    Login(String),
    Logout,
}
pub enum Outcome {
    Accounts(Accounts),
    Summary {
        user: u64,
        counts: Counts,
    },
    Created {
        key: QrLoginChallenge,
        image: image::RgbaImage,
    },
    Waiting,
    Scanned,
    Expired,
    SignedIn(Accounts),
    Cancelled,
}
impl From<AccountSnapshot> for Accounts {
    fn from(value: AccountSnapshot) -> Self {
        Self {
            revision: value.revision,
            accounts: value
                .accounts
                .into_iter()
                .map(|a| Account {
                    user_id: a.user_id as u64,
                    nickname: a.nickname,
                    avatar_url: a.avatar_url,
                    has_cookie: a.has_cookie,
                })
                .collect(),
            active_user_id: value.active_user_id.and_then(|id| u64::try_from(id).ok()),
        }
    }
}
pub async fn run(app: &AppServices, job: Job, cancelled: &Cancellation) -> Result<Outcome> {
    if cancelled.is_cancelled() {
        return Ok(Outcome::Cancelled);
    }
    let result = match job {
        Job::Accounts => {
            return Ok(Outcome::Accounts(
                app.accounts().snapshot()?.result().await?.into(),
            ));
        }
        Job::Summary(user) => {
            let counts = app.ncm().subscription_counts(user)?.result().await?;
            return Ok(Outcome::Summary {
                user,
                counts: Counts {
                    playlists: counts.playlists,
                    albums: counts.albums,
                    artists: counts.artists,
                },
            });
        }
        Job::Logout => {
            return Ok(Outcome::Accounts(
                app.accounts().logout()?.result().await?.into(),
            ));
        }
        Job::Create => {
            app.accounts()
                .begin_qr_login(cancelled.clone())?
                .result()
                .await?
        }
        Job::Poll(challenge) => {
            app.accounts()
                .poll_qr_login(challenge, cancelled.clone())?
                .result()
                .await?
        }
        Job::Login(cookie) => {
            app.accounts()
                .login_with_cookie(cookie, cancelled.clone())?
                .result()
                .await?
        }
    };
    Ok(match result {
        LoginResult::Challenge(challenge) => {
            let qr = qrcode::QrCode::with_error_correction_level(
                challenge.login_url().as_bytes(),
                qrcode::EcLevel::H,
            )?;
            let edge = qr.width() as u32;
            let scale = 6;
            let mut image = image::RgbaImage::from_pixel(
                (edge + 2) * scale,
                (edge + 2) * scale,
                image::Rgba([255; 4]),
            );
            for y in 0..edge {
                for x in 0..edge {
                    if qr[(x as usize, y as usize)] == qrcode::Color::Dark {
                        for dy in 0..scale {
                            for dx in 0..scale {
                                image.put_pixel(
                                    (x + 1) * scale + dx,
                                    (y + 1) * scale + dy,
                                    image::Rgba([0, 0, 0, 255]),
                                );
                            }
                        }
                    }
                }
            }
            Outcome::Created {
                key: challenge,
                image,
            }
        }
        LoginResult::Waiting => Outcome::Waiting,
        LoginResult::Scanned => Outcome::Scanned,
        LoginResult::Expired => Outcome::Expired,
        LoginResult::SignedIn(accounts) => Outcome::SignedIn(accounts.into()),
    })
}
pub fn cancellation() -> Cancellation {
    Cancellation::default()
}
