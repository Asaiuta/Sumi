//! Search input actions share one selection-preserving paste path.
use super::*;
use crate::{
    assets::Icon,
    menu::{Menu, MenuItem},
};

pub(super) fn build(
    input: Entity<InputState>,
    view: WeakEntity<SearchView>,
    menu: Menu,
    cx: &App,
) -> Menu {
    let selection = input.read(cx).selected_range();
    let copy_text = input.read(cx).selected_value().to_string();
    let copy = MenuItem::new(crate::tr!("search.context_copy"))
        .icon(Icon::Copy)
        .disabled(copy_text.is_empty())
        .on_click(move |_, _, cx| {
            if !copy_text.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
            }
        });
    let mut menu = menu.item(copy);
    for (label, icon, submit) in [
        (
            crate::tr!("search.context_paste"),
            Icon::ClipboardPaste,
            false,
        ),
        (
            crate::tr!("search.context_paste_and_search"),
            Icon::Search,
            true,
        ),
    ] {
        let input = input.clone();
        let view = view.clone();
        let selection = selection.clone();
        menu = menu.item(
            MenuItem::new(label)
                .icon(icon)
                .on_click(move |_, window, cx| {
                    let Some(text) = cx
                        .read_from_clipboard()
                        .and_then(|item| item.text())
                        .filter(|text| !text.is_empty())
                    else {
                        return;
                    };
                    let _ = view.update(cx, |this, cx| {
                        input.update(cx, |state, cx| {
                            state.set_selected_range(selection.clone(), cx);
                            state.replace(text, window, cx);
                            if !submit {
                                state.focus(window, cx);
                            }
                        });
                        if submit {
                            let query = input.read(cx).value().to_string();
                            this.submit(query, Kind::Song, window, cx);
                        }
                    });
                }),
        );
    }
    menu
}
