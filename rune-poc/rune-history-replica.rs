//! Bageshuo "History" page — pixel-faithful Rune replica of the original Tauri/React UI.
//! Colours & geometry extracted from the original bundle CSS + pixel measurements of the screenshot.
//! `cargo run -p hello -- --snap history.png --scale 1` renders headlessly.

#![forbid(unsafe_code)]

use rune::tok::TextStyle;
use rune::{AppSpec, Color, Cx, El, Icon, col, el, icon, row, text};

// ---- Palette: exact values from original CSS / pixel sampling ----
fn c(hex: &str) -> Color { rune::color::hex(hex).unwrap_or(Color::BLACK) }
fn canvas() -> Color  { c("#f3f4f5") } // sidebar + window bg
fn surface() -> Color { Color::WHITE }
fn ink() -> Color     { c("#1a1c1f") }
fn ink2() -> Color    { c("#3b3c40") }
fn muted() -> Color   { c("#969799") }
fn hairline() -> Color{ c("#e7eaee") }
fn seg_bg() -> Color  { c("#f2f3f5") }
fn chip() -> Color    { c("#f4f5f6") }
fn blue() -> Color    { c("#1a75ff") }

fn f(size: f32, weight: f32) -> TextStyle { TextStyle::new(size, weight) }

struct State;

// ---- SVG icons matching the original line-art style ----
static MIC: Icon = Icon {
    name: "mic", view: 24.0,
    body: r##"<rect x="9" y="2.5" width="6" height="11" rx="3" stroke="currentColor" fill="none" stroke-width="1.8"/><path d="M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v3.5M8.5 21.5h7" stroke="currentColor" fill="none" stroke-width="1.8" stroke-linecap="round"/>"##,
};
static CLOCK_FILLED: Icon = Icon {
    name: "clock-filled", view: 24.0,
    body: r##"<circle cx="12" cy="12" r="9" fill="currentColor"/><path d="M12 6.5V12l3.5 2" stroke="#ffffff" fill="none" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"##,
};
static GAUGE: Icon = Icon {
    name: "gauge", view: 24.0,
    body: r##"<path d="M4.2 17a9 9 0 1 1 15.6 0" stroke="currentColor" fill="none" stroke-width="1.8" stroke-linecap="round"/><path d="M12 13.5l4-3.2" stroke="currentColor" fill="none" stroke-width="1.8" stroke-linecap="round"/><circle cx="12" cy="14" r="1.4" fill="currentColor"/>"##,
};
static BOOK_A: Icon = Icon {
    name: "book-a", view: 24.0,
    body: r##"<rect x="4" y="3" width="16" height="18" rx="2" stroke="currentColor" fill="none" stroke-width="1.7"/><path d="M4 7.5h16" stroke="currentColor" stroke-width="1.7"/><path d="M8.4 16l1.6-4h3.2l1.6 4M9.6 14.2h3.2" stroke="currentColor" fill="none" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"##,
};
static SEARCH: Icon = Icon {
    name: "search", view: 20.0,
    body: r##"<circle cx="8.5" cy="8.5" r="5.5" stroke="currentColor" fill="none" stroke-width="1.6"/><path d="M12.6 12.6L17 17" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"##,
};
static MORE: Icon = Icon {
    name: "more", view: 20.0,
    body: r##"<circle cx="10" cy="4" r="1.3" fill="currentColor"/><circle cx="10" cy="10" r="1.3" fill="currentColor"/><circle cx="10" cy="16" r="1.3" fill="currentColor"/>"##,
};
static DOWNLOAD: Icon = Icon {
    name: "download", view: 20.0,
    body: r##"<path d="M10 3v9m0 0l-3.2-3.2M10 12l3.2-3.2M4 14.5v1.8A1.7 1.7 0 0 0 5.7 18h8.6a1.7 1.7 0 0 0 1.7-1.7v-1.8" stroke="currentColor" fill="none" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"##,
};
static INFO: Icon = Icon {
    name: "info", view: 16.0,
    body: r##"<circle cx="8" cy="8" r="6.2" stroke="currentColor" fill="none" stroke-width="1.3"/><path d="M8 7v4" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/><circle cx="8" cy="4.7" r="0.85" fill="currentColor"/>"##,
};
static CHEV: Icon = Icon {
    name: "chevron", view: 16.0,
    body: r##"<path d="M4 6l4 4 4-4" stroke="currentColor" fill="none" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"##,
};
static GEAR: Icon = Icon {
    name: "gear", view: 20.0,
    body: r##"<circle cx="10" cy="10" r="2.6" stroke="currentColor" fill="none" stroke-width="1.4"/><path d="M10 2.5v2M10 15.5v2M2.5 10h2M15.5 10h2M4.7 4.7l1.4 1.4M13.9 13.9l1.4 1.4M4.7 15.3l1.4-1.4M13.9 6.1l1.4-1.4" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"##,
};
static BEE: Icon = Icon {
    name: "bee", view: 20.0,
    body: r##"<circle cx="10" cy="11" r="5.4" fill="currentColor"/><path d="M5.2 10h9.6M5.6 13h8.8" stroke="#f7c948" stroke-width="1.7"/><circle cx="7.8" cy="8.4" r="0.9" fill="#f7c948"/><circle cx="12.2" cy="8.4" r="0.9" fill="#f7c948"/>"##,
};

fn nav_item(ic: &'static Icon, label: &str, active: bool) -> El {
    row().h(38.0).w(171.0).gap(12.0).center_y().padding(11.0).radius(8.0)
        .fill(if active { c("#e8eaed") } else { Color::TRANSPARENT })
        .child(icon(ic, 19.0).color(if active { ink() } else { c("#4a4d52") }))
        .child(text(label).font(f(13.5, if active {600.0} else {480.0}))
            .color(c("#2c2e33")))
}

fn tag(s: &str) -> El {
    text(s).font(f(10.5, 500.0)).color(c("#909399"))
        .px(9.0).py(4.0).radius(4.0).fill(chip())
}

fn history_row(time: &str, title: &str, sub: Option<&str>, tag_s: &str, dim: bool) -> El {
    let tcol = if dim { muted() } else { ink2() };
    let mut body = col().gap(5.0);
    body = body.child(
        row().gap(5.0).center_y()
            .child(if dim { icon(&INFO, 14.0).color(muted()) } else { el().w(0.0) })
            .child(text(title).font(f(13.0, 600.0)).color(tcol))
    );
    if let Some(s) = sub {
        body = body.child(
            row().gap(5.0).center_y()
                .child(icon(&INFO, 13.0).color(muted()))
                .child(text(s).font(f(11.0, 400.0)).color(muted()))
        );
    }
    row().w_full().py(16.0).px(20.0).gap(12.0).center_y()
        .child(text(time).font(f(11.0, 400.0)).color(muted()).w(50.0))
        .child(body)
        .child(el().w_full())
        .child(tag(tag_s))
}

fn view(_s: &State, _cx: &mut Cx<State>) -> El {
    // ---- sidebar: 203px, #f3f4f5 ----
    let sidebar = col().w(203.0).h_full().padding(18.0).fill(canvas())
        .child(
            row().h(34.0).gap(7.0).center_y()
                .child(icon(&BEE, 22.0))
                .child(row().gap(0.0).center_y()
                    .child(text("网易八哥").font(f(12.5, 700.0)).color(ink()))
                    .child(text("说").font(f(12.5, 700.0)).color(c("#debb0b"))))
        )
        .child(el().h(22.0))
        .child(nav_item(&MIC, "首页", false))
        .child(nav_item(&CLOCK_FILLED, "历史", true))
        .child(nav_item(&GAUGE, "使用情况", false))
        .child(nav_item(&BOOK_A, "词典", false))
        // bottom cluster pinned to foot
        .child(
            col().absolute(0.0, 500.0).gap(9.0).w(167.0)
                .child(
                    row().h(32.0).gap(7.0).center().radius(7.0).fill(Color::WHITE)
                        .child(icon(&DOWNLOAD, 15.0).color(ink()))
                        .child(text("下载手机版").font(f(11.5, 600.0)).color(ink()))
                )
                .child(
                    col().gap(8.0).padding(11.0).radius(9.0).fill(Color::WHITE)
                        .child(text("本周已输入").font(f(10.5, 400.0)).color(muted()))
                        .child(text("1,067 字").font(f(16.0, 700.0)).color(ink()))
                        .child(el().w_full().h(1.0).fill(c("#eceef0")))
                        .child(
                            row().gap(7.0).center_y()
                                .child(el().size(20.0, 20.0).radius(10.0).fill(c("#c98a5b"))
                                    .child(text("A").font(f(10.0, 600.0)).color(Color::WHITE).center()))
                                .child(text("Alice").font(f(11.0, 600.0)).color(ink()))
                                .child(el().w(70.0))
                                .child(icon(&GEAR, 15.0).color(c("#8a8d93")))
                        )
                )
        );

    // ---- top of main card ----
    let segment = row().gap(4.0).padding(3.0).radius(8.0).fill(seg_bg())
        .child(text("全部").font(f(12.0, 550.0)).color(ink()).px(14.0).py(7.0).radius(6.0).fill(Color::WHITE))
        .child(text("口述").font(f(12.0, 500.0)).color(muted()).px(14.0).py(7.0))
        .child(text("翻译").font(f(12.0, 500.0)).color(muted()).px(14.0).py(7.0));

    let banner = row().w_full().py(18.0).px(20.0).gap(10.0).center_y().radius(10.0).fill(c("#f7f8fa"))
        .child(
            col().gap(5.0)
                .child(text("保存历史").font(f(12.5, 600.0)).color(ink()))
                .child(text("历史记录仅保存在本地").font(f(11.0, 400.0)).color(muted()))
        )
        .child(el().w_full())
        .child(
            row().gap(6.0).center().px(11.0).py(7.0).radius(6.0).fill(Color::WHITE)
                .child(text("1 个月").font(f(11.0, 500.0)).color(ink2()))
                .child(icon(&CHEV, 13.0).color(muted()))
        );

    let list1 = col().w_full().radius(10.0).fill(Color::WHITE).border(1.0, hairline())
        .child(history_row("15:21", "嗨，你好。", None, "口述", false))
        .child(el().w_full().h(1.0).fill(c("#f0f1f2")))
        .child(history_row("14:44", "客户问我们今天能不能交付", Some("内容可能不完整，已保留识别内容"), "翻译", false))
        .child(el().w_full().h(1.0).fill(c("#f0f1f2")))
        .child(history_row("14:40", "暂时无法完成，请稍后再试", None, "口述", true));

    let list2 = col().w_full().radius(10.0).fill(Color::WHITE).border(1.0, hairline())
        .child(
            col().w_full().py(13.0).px(20.0).gap(4.0)
                .child(text("17:28").font(f(11.0, 400.0)).color(muted()))
                .child(row().gap(6.0).center_y()
                    .child(text("你好，很高兴认识你").font(f(12.5, 400.0)).color(muted()))
                    .child(el().w_full())
                    .child(tag("翻译")))
                .child(text("Hi, nice to meet you.").font(f(13.0, 600.0)).color(ink2()))
        );

    let section = |t: &str| text(t).font(f(11.5, 500.0)).color(c("#6b6e73")).py(2.0);

    // Content column fixed at 658pt (original measures x=268..926), centred in the card.
    let content = col().absolute(62.0, 46.0).w(658.0).gap(18.0)
        .child(text("历史").font(f(20.0, 700.0)).color(ink()))
        .child(
            row().w_full().gap(12.0).center_y()
                .child(segment)
                .child(el().w_full())
                .child(icon(&SEARCH, 18.0).color(muted()))
                .child(icon(&MORE, 18.0).color(muted()))
        )
        .child(banner)
        .child(section("今天"))
        .child(list1)
        .child(section("12月13日"))
        .child(list2);

    let main = col().w_full().h_full().fill(surface()).radius(14.0)
        .child(content);

    row().w_full().h_full().gap(1.0).padding(2.0).fill(canvas())
        .child(sidebar.radius(12.0))
        .child(main)
}

fn main() {
    rune::run(AppSpec::<State>::new("Bageshuo History", (1000.0, 700.0), || State, view));
}
