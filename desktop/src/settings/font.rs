//! Enumerate once per visible window, only for the picker or a saved preference.
use super::*;
use gpui_kit::component::{
    IndexPath,
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
};
use preferences::UiFont;

type Families = SearchableVec<Choice>;

pub(crate) struct Fonts {
    pub(crate) families: Arc<[UiFont]>,
    pub(crate) active: Font,
    fallback: SharedString,
    missing: bool,
    picker: Option<Entity<SelectState<Families>>>,
}

impl Default for Fonts {
    fn default() -> Self {
        Self {
            families: Arc::from([]),
            active: font(UI_FONT),
            fallback: UI_FONT.into(),
            missing: false,
            picker: None,
        }
    }
}

// Icon and symbol encodings can draw Latin characters as pictures.
fn text_family(name: &str) -> bool {
    !name.is_empty()
        && !matches!(name, "D050000L" | "OpenSymbol" | "Segoe MDL2 Assets")
        && !name.to_ascii_lowercase().split_whitespace().any(|part| {
            matches!(
                part,
                "emoji" | "icons" | "music" | "symbol" | "symbols" | "wingdings" | "webdings"
            )
        })
}

impl Fonts {
    fn load(&mut self, cx: &App) {
        let mut families = vec![UiFont::default()];
        families.extend(
            cx.text_system()
                .all_font_names()
                .into_iter()
                .filter(|name| text_family(name))
                .filter_map(|name| UiFont::try_from(name).ok()),
        );
        self.fallback = [
            UI_FONT,
            "Microsoft YaHei",
            "Noto Sans CJK SC",
            "Source Han Sans SC",
            "Noto Sans SC",
            "DengXian",
            "SimSun",
            "Microsoft JhengHei",
            "Noto Sans CJK TC",
        ]
        .into_iter()
        .filter_map(|name| UiFont::try_from(name.to_owned()).ok()?.installed(&families))
        .find(|family| {
            let id = cx
                .text_system()
                .resolve_font(&font(family.name().to_owned()));
            cx.text_system()
                .advance(id, px(14.), '中')
                .is_ok_and(|a| a.width > px(0.))
        })
        .map_or_else(|| ".SystemUIFont".into(), |f| f.name().to_owned().into());
        self.families = families.into();
    }
}

#[derive(Clone)]
struct Choice {
    family: UiFont,
    fallback: SharedString,
}

impl Choice {
    fn face(&self) -> Font {
        if self.family.is_default() || self.family.name() == self.fallback.as_ref() {
            return font(self.fallback.clone());
        }
        Font {
            fallbacks: Some(FontFallbacks::from_fonts(vec![self.fallback.to_string()])),
            ..font(self.family.name().to_owned())
        }
    }
}

impl SelectItem for Choice {
    type Value = UiFont;

    fn title(&self) -> SharedString {
        self.family.label().to_owned().into()
    }

    fn value(&self) -> &UiFont {
        &self.family
    }

    fn matches(&self, query: &str) -> bool {
        self.family.matches(query)
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        row()
            .w_full()
            .gap(dp(6.))
            .child(
                div()
                    .w(dp(48.))
                    .flex_none()
                    .font(self.face())
                    .child("Aa 字"),
            )
            .child(div().flex_1().min_w_0().truncate().child(self.title()))
    }
}

impl Desktop {
    pub(crate) fn sync_font(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let requested = self.prefs.font;
        if self.fonts.picker.is_none() && self.page != Page::Settings && requested.is_default() {
            return;
        }
        if self.fonts.families.is_empty() {
            self.fonts.load(cx);
        }
        let families = &self.fonts.families;
        let selected = requested.installed(families);
        let choice = |family| Choice {
            family,
            fallback: self.fonts.fallback.clone(),
        };
        self.fonts.missing = selected.is_none();
        self.fonts.active = choice(selected.unwrap_or_default()).face();
        if let Some(picker) = &self.fonts.picker {
            if picker.read(cx).selected_value() != selected.as_ref() {
                picker.update(cx, |picker, cx| {
                    picker.set_selected_value(&selected.unwrap_or(requested), w, cx)
                });
            }
            return;
        }
        if self.page != Page::Settings {
            return;
        }
        let index = families
            .iter()
            .position(|v| Some(*v) == selected)
            .map(|ix| IndexPath::default().row(ix));
        let choices = families.iter().copied().map(choice).collect::<Vec<_>>();
        let picker =
            cx.new(|cx| SelectState::new(Families::new(choices), index, w, cx).searchable(true));
        cx.subscribe_in(&picker, w, |s, _, event: &SelectEvent<Families>, w, cx| {
            if let SelectEvent::Confirm(Some(font)) = event
                && s.page == Page::Settings
                && !s.transfer.busy()
                && !s.ask_close
                && w.is_window_active()
                && s.fonts.families.contains(font)
            {
                s.prefs.font = *font;
                s.refresh_theme(w, cx, true);
            } else {
                s.sync_font(w, cx);
            }
        })
        .detach();
        self.fonts.picker = Some(picker);
    }

    pub(crate) fn reset_font(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Settings || self.transfer.busy() || self.ask_close {
            return;
        }
        self.prefs.font = UiFont::default();
        self.refresh_theme(w, cx, true);
        if let Some(picker) = &self.fonts.picker {
            picker.read(cx).focus_handle(cx).focus(w, cx);
        }
    }

    pub(super) fn font_control(&self, narrow: bool, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let Some(picker) = &self.fonts.picker else {
            return text("暂时无法读取字体", 14., p.warning);
        };
        let select = Select::new(picker)
            .accessibility_label("界面字体")
            .icon(component::Icon::default().data(Icon::Expand.svg().as_bytes()))
            .search_placeholder("搜索已安装的字体")
            .placeholder("系统默认")
            .menu_max_h(dp(195.))
            .empty(|_, _| div().p(dp(10.)).child("未找到匹配的字体"));
        col()
            .gap(dp(6.))
            .w_full()
            .font_family(self.fonts.fallback.clone())
            .child(
                row()
                    .gap(dp(8.))
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .child(
                        row()
                            .gap(dp(6.))
                            .flex_none()
                            .child(text("界面字体", 14., p.text))
                            .when(!self.prefs.font.is_default(), |e| {
                                e.child(
                                    self.button(FontReset, "将界面字体恢复为系统默认", false, cx)
                                        .px(dp(7.))
                                        .h(dp(28.))
                                        .child(text("恢复默认", 13., p.accent))
                                        .a11y_disabled(false),
                                )
                            }),
                    )
                    .child(
                        div()
                            .w(dp(234.))
                            .when(narrow, |e| e.flex_grow(1.))
                            .child(select),
                    ),
            )
            .when(self.fonts.missing, |e| {
                e.child(text("所选字体不可用，暂用系统默认。", 13., p.warning))
            })
    }
}
