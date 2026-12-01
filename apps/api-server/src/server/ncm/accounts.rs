use super::{ActiveNcmAccountRequest, NcmAccountPath, UpsertNcmAccountRequest};
use crate::server::http_responses::application_error_response;
use actix_web::{web, HttpResponse};
use sumi_application::app_database::NcmAccountUpsert;
use sumi_application::application::{
    accounts::AccountSnapshot, jobs::Ticket, AppError, AppServices,
};

async fn respond(ticket: Result<Ticket<AccountSnapshot>, AppError>) -> HttpResponse {
    let result = async { ticket?.result().await }.await;
    match result {
        Ok(snapshot) => HttpResponse::Ok().json(serde_json::json!({
            "status": "success", "accounts": snapshot.accounts, "active_user_id": snapshot.active_user_id,
        })),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn list_ncm_accounts(data: web::Data<AppServices>) -> HttpResponse {
    respond(data.accounts().snapshot()).await
}

pub(super) async fn refresh_active_ncm_account(data: web::Data<AppServices>) -> HttpResponse {
    respond(data.accounts().refresh()).await
}

pub(super) async fn logout_active_ncm_account(data: web::Data<AppServices>) -> HttpResponse {
    respond(data.accounts().logout()).await
}

pub(super) async fn clear_active_ncm_account(data: web::Data<AppServices>) -> HttpResponse {
    respond(data.accounts().clear()).await
}

pub(super) async fn daily_signin_active_ncm_account(data: web::Data<AppServices>) -> HttpResponse {
    respond(data.accounts().sign_in()).await
}

pub(super) async fn upsert_ncm_account(
    data: web::Data<AppServices>,
    body: web::Json<UpsertNcmAccountRequest>,
) -> HttpResponse {
    let input = body.into_inner();
    respond(data.accounts().save(NcmAccountUpsert {
        user_id: input.user_id,
        nickname: input.nickname,
        avatar_url: input.avatar_url,
        cookie: input.cookie,
        vip_type: input.vip_type,
        level: input.level,
        signin_at_ms: input.signin_at_ms,
    }))
    .await
}

pub(super) async fn set_active_ncm_account(
    data: web::Data<AppServices>,
    body: web::Json<ActiveNcmAccountRequest>,
) -> HttpResponse {
    respond(data.accounts().select(body.user_id)).await
}

pub(super) async fn delete_ncm_account(
    data: web::Data<AppServices>,
    path: web::Path<NcmAccountPath>,
) -> HttpResponse {
    respond(data.accounts().delete(path.user_id)).await
}
