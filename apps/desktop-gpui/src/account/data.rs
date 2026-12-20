use anyhow::Result;
use sumi_application::{
    app_database::{AccountProvider, ProviderAccountSummary, StoredProviderAccounts},
    application::{
        AppServices,
        accounts::{
            AccountSnapshot, AccountSummary,
            login::{LoginResult, QrLoginChallenge},
        },
        jobs::Cancellation,
        ncm::native_operations::SubscriptionCounts,
        provider_accounts::{
            KugouAccountEdition, KugouLoginChallenge, ProviderLoginOutcome, QqLoginChallenge,
        },
    },
};

pub use sumi_application::application::{
    accounts::AccountSnapshot as Accounts, ncm::native_operations::SubscriptionCounts as Counts,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AccountPlatform {
    #[default]
    Ncm,
    Kugou,
    Qq,
}

impl AccountPlatform {
    pub const ALL: [Self; 3] = [Self::Ncm, Self::Kugou, Self::Qq];

    pub const fn index(self) -> usize {
        match self {
            Self::Ncm => 0,
            Self::Kugou => 1,
            Self::Qq => 2,
        }
    }

    pub const fn icon(self) -> crate::assets::Icon {
        match self {
            Self::Ncm => crate::assets::Icon::NetEaseMusic,
            Self::Kugou => crate::assets::Icon::KugouMusic,
            Self::Qq => crate::assets::Icon::QqMusic,
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Ncm => "onboarding.netease",
            Self::Kugou => "account.kugou_music",
            Self::Qq => "player.comments_qq",
        }
    }
}

#[derive(Clone)]
pub enum QrChallenge {
    Ncm(QrLoginChallenge),
    Kugou(KugouLoginChallenge),
    Qq(QqLoginChallenge),
}

impl QrChallenge {
    pub fn platform(&self) -> AccountPlatform {
        match self {
            Self::Ncm(_) => AccountPlatform::Ncm,
            Self::Kugou(_) => AccountPlatform::Kugou,
            Self::Qq(_) => AccountPlatform::Qq,
        }
    }
}

pub enum Job {
    Accounts,
    Summary((u64, u64)),
    Create {
        platform: AccountPlatform,
        kugou_edition: KugouAccountEdition,
    },
    Poll(QrChallenge),
    Login {
        platform: AccountPlatform,
        kugou_edition: KugouAccountEdition,
        raw: String,
    },
    RefreshProvider(AccountProvider),
    Logout(AccountPlatform),
}

pub enum Outcome {
    Accounts {
        ncm: Accounts,
        providers: Vec<StoredProviderAccounts>,
    },
    Summary {
        account: (u64, u64),
        counts: Counts,
    },
    Created {
        key: QrChallenge,
        image: image::RgbaImage,
    },
    Waiting,
    Scanned,
    Expired,
    SignedInNcm(Accounts),
    SignedInProvider(StoredProviderAccounts),
    ProviderUpdated {
        snapshot: StoredProviderAccounts,
        refreshed: bool,
    },
    Cancelled,
}

pub fn active(accounts: &AccountSnapshot) -> Option<&AccountSummary> {
    accounts
        .accounts
        .iter()
        .find(|account| Some(account.user_id) == accounts.active_user_id && account.has_cookie)
}

pub fn active_user_id(accounts: &AccountSnapshot) -> Option<u64> {
    active(accounts).and_then(|account| u64::try_from(account.user_id).ok())
}

pub fn active_provider(snapshot: &StoredProviderAccounts) -> Option<&ProviderAccountSummary> {
    let active_id = snapshot.active_account_id.as_deref()?;
    snapshot
        .accounts
        .iter()
        .find(|account| account.account_id == active_id && account.has_credentials)
}

pub async fn run(app: &AppServices, job: Job, cancelled: &Cancellation) -> Result<Outcome> {
    if cancelled.is_cancelled() {
        return Ok(Outcome::Cancelled);
    }
    match job {
        Job::Accounts => {
            let ncm = app.accounts().snapshot()?.result().await?;
            let providers = app.provider_accounts().all_snapshots()?.result().await?;
            Ok(Outcome::Accounts { ncm, providers })
        }
        Job::Summary(account) => {
            let counts: SubscriptionCounts = app
                .ncm_catalog()
                .subscription_counts(account)?
                .result()
                .await?;
            Ok(Outcome::Summary { account, counts })
        }
        Job::Logout(AccountPlatform::Ncm) => {
            let ncm = app.accounts().logout()?.result().await?;
            let providers = app.provider_accounts().all_snapshots()?.result().await?;
            Ok(Outcome::Accounts { ncm, providers })
        }
        Job::Logout(AccountPlatform::Kugou) => Ok(Outcome::ProviderUpdated {
            snapshot: app
                .provider_accounts()
                .logout(AccountProvider::Kugou)?
                .result()
                .await?,
            refreshed: false,
        }),
        Job::Logout(AccountPlatform::Qq) => Ok(Outcome::ProviderUpdated {
            snapshot: app
                .provider_accounts()
                .logout(AccountProvider::Qq)?
                .result()
                .await?,
            refreshed: false,
        }),
        Job::RefreshProvider(provider) => {
            let snapshot = match provider {
                AccountProvider::Kugou => {
                    app.provider_accounts()
                        .refresh_kugou(cancelled.clone())?
                        .result()
                        .await?
                }
                AccountProvider::Qq => {
                    app.provider_accounts()
                        .refresh_qq(cancelled.clone())?
                        .result()
                        .await?
                }
            };
            Ok(Outcome::ProviderUpdated {
                snapshot,
                refreshed: true,
            })
        }
        Job::Create {
            platform: AccountPlatform::Ncm,
            ..
        } => {
            let result = app
                .accounts()
                .begin_qr_login(cancelled.clone())?
                .result()
                .await?;
            map_ncm_login(result)
        }
        Job::Create {
            platform: AccountPlatform::Kugou,
            kugou_edition,
        } => {
            let challenge = app
                .provider_accounts()
                .begin_kugou_qr(kugou_edition, cancelled.clone())?
                .result()
                .await?;
            let image = render_qr_url(&challenge.login_url)?;
            Ok(Outcome::Created {
                key: QrChallenge::Kugou(challenge),
                image,
            })
        }
        Job::Create {
            platform: AccountPlatform::Qq,
            ..
        } => {
            let challenge = app
                .provider_accounts()
                .begin_qq_qr(cancelled.clone())?
                .result()
                .await?;
            let image = image::load_from_memory(&challenge.png_bytes)?.to_rgba8();
            Ok(Outcome::Created {
                key: QrChallenge::Qq(challenge),
                image,
            })
        }
        Job::Poll(QrChallenge::Ncm(challenge)) => {
            let result = app
                .accounts()
                .poll_qr_login(challenge, cancelled.clone())?
                .result()
                .await?;
            map_ncm_login(result)
        }
        Job::Poll(QrChallenge::Kugou(challenge)) => {
            let result = app
                .provider_accounts()
                .poll_kugou_qr(challenge, cancelled.clone())?
                .result()
                .await?;
            Ok(map_provider_login(result))
        }
        Job::Poll(QrChallenge::Qq(challenge)) => {
            let result = app
                .provider_accounts()
                .poll_qq_qr(challenge, cancelled.clone())?
                .result()
                .await?;
            Ok(map_provider_login(result))
        }
        Job::Login {
            platform: AccountPlatform::Ncm,
            raw,
            ..
        } => {
            let result = app
                .accounts()
                .login_with_cookie(raw, cancelled.clone())?
                .result()
                .await?;
            map_ncm_login(result)
        }
        Job::Login {
            platform: AccountPlatform::Kugou,
            kugou_edition,
            raw,
        } => {
            let snapshot = app
                .provider_accounts()
                .login_kugou_manual(kugou_edition, raw, cancelled.clone())?
                .result()
                .await?;
            Ok(Outcome::SignedInProvider(snapshot))
        }
        Job::Login {
            platform: AccountPlatform::Qq,
            raw,
            ..
        } => {
            let snapshot = app
                .provider_accounts()
                .login_qq_manual(raw, cancelled.clone())?
                .result()
                .await?;
            Ok(Outcome::SignedInProvider(snapshot))
        }
    }
}

fn map_ncm_login(result: LoginResult) -> Result<Outcome> {
    Ok(match result {
        LoginResult::Challenge(challenge) => {
            let image = render_qr_url(&challenge.login_url())?;
            Outcome::Created {
                key: QrChallenge::Ncm(challenge),
                image,
            }
        }
        LoginResult::Waiting => Outcome::Waiting,
        LoginResult::Scanned => Outcome::Scanned,
        LoginResult::Expired => Outcome::Expired,
        LoginResult::SignedIn(accounts) => Outcome::SignedInNcm(accounts),
    })
}

fn map_provider_login(result: ProviderLoginOutcome) -> Outcome {
    match result {
        ProviderLoginOutcome::Waiting => Outcome::Waiting,
        ProviderLoginOutcome::Scanned => Outcome::Scanned,
        ProviderLoginOutcome::Expired => Outcome::Expired,
        ProviderLoginOutcome::SignedIn(snapshot) => Outcome::SignedInProvider(snapshot),
    }
}

fn render_qr_url(url: &str) -> Result<image::RgbaImage> {
    let qr = qrcode::QrCode::with_error_correction_level(url.as_bytes(), qrcode::EcLevel::H)?;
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
    Ok(image)
}

pub fn cancellation() -> Cancellation {
    Cancellation::default()
}
