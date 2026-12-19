use super::*;
use std::{cell::Cell, rc::Rc};

const ORIGIN: &str = "https://music.163.com";
const LOGIN_URL: &str = "https://music.163.com/#/login";

pub(super) struct LoginWindow {
    handle: Rc<Cell<Option<WindowHandle<WebLogin>>>>,
    _watch: Task<()>,
}

struct WebLogin {
    webview: wry::Result<Rc<wry::WebView>>,
}

impl Render for WebLogin {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl LoginWindow {
    pub(super) fn close(self, cx: &mut App) {
        if let Some(handle) = self.handle.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }
}

impl AccountView {
    pub(super) fn start_web_login(&mut self, cx: &mut Context<Self>) {
        if self.web_login.is_some() {
            return;
        }
        let Ok(data_dir) = crate::runtime::data_directory() else {
            self.error = Some(crate::tm!("account.web_login_unavailable"));
            cx.notify();
            return;
        };
        self.stop(cx);
        self.key = None;
        self.error = None;
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(900.), px(680.)),
                cx,
            ))),
            ..Default::default()
        };
        let opening = cx.open_window(options, move |window, cx| {
            window.set_window_title(crate::tr!("account.web_login").as_ref());
            let mut context = wry::WebContext::new(Some(data_dir.join("ncm-web-login")));
            let webview = wry::WebViewBuilder::new_with_web_context(&mut context)
                .with_url(LOGIN_URL)
                .with_incognito(true)
                .with_devtools(false)
                .with_navigation_handler(|url| {
                    url == ORIGIN
                        || url
                            .strip_prefix(ORIGIN)
                            .is_some_and(|rest| rest.starts_with('/'))
                })
                .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
                .build(window)
                .map(Rc::new);
            cx.new(|_| WebLogin { webview })
        });
        let handle_slot = Rc::new(Cell::new(None));
        let watch_handle = handle_slot.clone();
        let watch = cx.spawn(async move |view, cx| {
            let Ok(handle) = opening.await else {
                let _ = view.update(cx, |this, cx| {
                    this.web_login = None;
                    this.error = Some(crate::tm!("account.web_login_unavailable"));
                    cx.notify();
                });
                return;
            };
            let webview = handle.update(cx, |view, _, _| view.webview.as_ref().ok().cloned());
            let Ok(Some(webview)) = webview else {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
                let _ = view.update(cx, |this, cx| {
                    this.web_login = None;
                    this.error = Some(crate::tm!("account.web_login_unavailable"));
                    cx.notify();
                });
                return;
            };
            watch_handle.set(Some(handle));
            let result = loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if handle.update(cx, |_, _, _| ()).is_err() {
                    break None;
                }
                match session_cookie(&webview) {
                    Ok(Some(cookie)) => break Some(Ok(cookie)),
                    Ok(None) => {}
                    Err(_) => break Some(Err(())),
                }
            };
            let _ = view.update(cx, |this, cx| {
                if let Some(login) = this.web_login.take() {
                    login.close(cx);
                }
                match result {
                    Some(Ok(cookie)) => this.request(
                        data::Job::Login {
                            platform: data::AccountPlatform::Ncm,
                            kugou_edition: this.kugou_edition,
                            raw: cookie,
                        },
                        cx,
                    ),
                    Some(Err(())) => {
                        this.error = Some(crate::tm!("account.web_login_unavailable"));
                        cx.notify();
                    }
                    None if this.open && this.platform == data::AccountPlatform::Ncm => {
                        this.request_qr(cx)
                    }
                    None => {}
                }
            });
        });
        self.web_login = Some(LoginWindow {
            handle: handle_slot,
            _watch: watch,
        });
        cx.notify();
    }
}

fn session_cookie(webview: &wry::WebView) -> wry::Result<Option<String>> {
    let cookies = webview.cookies_for_url(ORIGIN)?;
    if !cookies
        .iter()
        .any(|cookie| cookie.name() == "MUSIC_U" && !cookie.value().is_empty())
    {
        return Ok(None);
    }
    let cookie = cookies
        .iter()
        .filter(|cookie| matches!(cookie.name(), "MUSIC_U" | "__csrf" | "NMTID" | "MUSIC_A"))
        .map(|cookie| cookie.stripped().to_string())
        .collect::<Vec<_>>()
        .join("; ");
    Ok(Some(cookie))
}
