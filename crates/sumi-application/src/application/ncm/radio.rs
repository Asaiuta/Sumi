//! NetEase FM modes and account-bound provider requests.
use super::{browse, native_operations::checked, *};
use crate::application::catalog::CatalogTrack;
use std::collections::VecDeque;

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FmMode {
    #[default]
    Default,
    Familiar,
    Explore,
    SceneRcmd,
}

impl FmMode {
    pub fn key(&self) -> &'static str {
        match self {
            Self::Default => "DEFAULT",
            Self::Familiar => "FAMILIAR",
            Self::Explore => "EXPLORE",
            Self::SceneRcmd => "SCENE_RCMD",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FmOptions {
    pub mode: FmMode,
    pub submode: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneCategory {
    Activities,
    Mood,
    Genres,
}

pub const SCENES: &[(SceneCategory, &[(&str, &str)])] = &[
    (
        SceneCategory::Activities,
        &[
            ("EXERCISE", "运动"),
            ("FOCUS", "专注"),
            ("SLEEP_HELP", "助眠"),
            ("COMMUTE", "出行"),
            ("COFFEE_SHOP", "咖啡馆"),
            ("TAKE_SHOWER", "洗澡"),
            ("GAMES", "游戏"),
        ],
    ),
    (
        SceneCategory::Mood,
        &[
            ("RELAX", "放松"),
            ("CHEERFUL", "欢快"),
            ("NIGHT_EMO", "伤感"),
            ("CURE", "治愈"),
            ("LYRICAL", "抒情"),
            ("SWEET", "情歌"),
            ("INSPIRATIONAL", "励志"),
            ("RAINY", "雨天"),
        ],
    ),
    (
        SceneCategory::Genres,
        &[
            ("GUOFENG", "国风"),
            ("CHINESE", "华语"),
            ("ENGLISH", "欧美"),
            ("YUEYU", "粤语"),
            ("JAPANESE", "日语"),
            ("K_POP", "K-Pop"),
            ("FRANCH", "法语"),
            ("GLOBAL", "全球"),
            ("ELECTRONIC", "电音"),
            ("RAP", "说唱"),
            ("ROCK", "摇滚"),
            ("FOLK", "民谣"),
            ("ACG", "二次元"),
            ("LIGHT", "轻音乐"),
            ("JAZZ", "爵士"),
            ("GUDIAN", "古典"),
            ("RHYTHM_BLUES", "R&B"),
            ("BLUE", "蓝调"),
            ("PUNK", "放克"),
            ("DANCE", "舞蹈"),
            ("LATIN", "拉丁"),
            ("COUNTRY", "乡村乐"),
            ("MANYAO", "慢摇DJ"),
            ("JINGDIAN", "经典"),
            ("ORIGINAL_MUSICIAL", "宝藏原创"),
            ("MUSICAL", "音乐剧"),
            ("YINGSHI", "影视"),
        ],
    ),
];

impl FmOptions {
    pub(in crate::application) fn validate(&self) -> Result<(), AppError> {
        let valid = match self.mode {
            FmMode::SceneRcmd => self.submode.as_deref().is_some_and(|key| {
                SCENES
                    .iter()
                    .flat_map(|(_, items)| *items)
                    .any(|(id, _)| *id == key)
            }),
            _ => self.submode.is_none(),
        };
        if valid {
            Ok(())
        } else {
            Err(AppError::InvalidInput(
                "Choose a valid FM mode or scene".into(),
            ))
        }
    }
}

pub(in crate::application) async fn fetch(
    context: &RequestContext,
    options: &FmOptions,
) -> Result<VecDeque<CatalogTrack>, AppError> {
    let query = NcmQuery::new()
        .cookie(context.cookie.as_deref().unwrap_or_default())
        .param("mode", options.mode.key())
        .param("submode", options.submode.as_deref().unwrap_or_default())
        .param("limit", "3");
    let body = checked(context.client.personal_fm_mode(&query).await?)?;
    let rows = body["data"]
        .as_array()
        .ok_or_else(|| AppError::Upstream("The FM response has no track list".into()))?;
    let mut seen = std::collections::HashSet::new();
    Ok(rows
        .iter()
        .filter_map(browse::song)
        .filter(|track| seen.insert(track.id))
        .take(3)
        .collect())
}
