pub(crate) mod metadata_match;

impl From<sumi_provider_http::ApiError> for super::AppError {
    fn from(error: sumi_provider_http::ApiError) -> Self {
        use sumi_provider_http::ApiError;
        match error {
            ApiError::InvalidInput(message) => Self::InvalidInput(message),
            ApiError::NotFound(message) => Self::NotFound(message),
            ApiError::Unauthorized(message) => Self::Unauthorized(message),
            ApiError::RateLimited(message) => Self::RateLimited(message),
            ApiError::Upstream(message) => Self::Upstream(message),
            ApiError::Failed(message) => Self::Failed(message),
        }
    }
}
