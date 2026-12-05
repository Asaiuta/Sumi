use anyhow::Result;
use sumi_application::application::{
    AppServices,
    accounts::{AccountSnapshot, AccountSummary, login::LoginResult},
    jobs::Cancellation,
    ncm::native_operations::SubscriptionCounts,
};

pub use sumi_application::application::{
    accounts::AccountSnapshot as Accounts, ncm::native_operations::SubscriptionCounts as Counts,
};

pub enum Job {
    Accounts,
    Summary((u64, u64)),
    Create,
    Poll(sumi_application::application::accounts::login::QrLoginChallenge),
    Login(String),
    Logout,
}

pub enum Outcome {
    Accounts(Accounts),
    Summary {
        account: (u64, u64),
        counts: Counts,
    },
    Created {
        key: sumi_application::application::accounts::login::QrLoginChallenge,
        image: image::RgbaImage,
    },
    Waiting,
    Scanned,
    Expired,
    SignedIn(Accounts),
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

pub async fn run(app: &AppServices, job: Job, cancelled: &Cancellation) -> Result<Outcome> {
    if cancelled.is_cancelled() {
        return Ok(Outcome::Cancelled);
    }
    let result = match job {
        Job::Accounts => {
            return Ok(Outcome::Accounts(
                app.accounts().snapshot()?.result().await?,
            ));
        }
        Job::Summary(account) => {
            let counts: SubscriptionCounts = app
                .ncm_catalog()
                .subscription_counts(account)?
                .result()
                .await?;
            return Ok(Outcome::Summary { account, counts });
        }
        Job::Logout => {
            return Ok(Outcome::Accounts(app.accounts().logout()?.result().await?));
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
        LoginResult::SignedIn(accounts) => Outcome::SignedIn(accounts),
    })
}

pub fn cancellation() -> Cancellation {
    Cancellation::default()
}
