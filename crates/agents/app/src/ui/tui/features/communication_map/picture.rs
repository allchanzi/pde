//! The map as one picture, for terminals that speak a graphics protocol
//! (Kitty, Sixel, iTerm2). Other terminals keep the text cards.
use layout::{
    backends::svg::SVGWriter,
    core::{
        base::Orientation,
        color::Color as Hex,
        geometry::{Point, get_size_for_str, pad_shape_scalar},
        style::{LineStyleKind, StyleAttr},
    },
    std_shapes::shapes::{Arrow, Element, LineEndKind, ShapeKind},
    topo::layout::VisualGraph,
};
use ratatui::{layout::Rect, style::Color};
use ratatui_image::{
    Resize,
    picker::{Picker, ProtocolType},
    protocol::Protocol,
};
use resvg::{tiny_skia, usvg};
use std::{sync::OnceLock, time::Instant};

static PICKER: OnceLock<Option<Picker>> = OnceLock::new();
thread_local! {
    static LAYING_OUT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// True while layout-rs runs: its panics are caught, so Factory's panic hook
/// must leave the terminal alone.
pub(crate) fn laying_out() -> bool {
    LAYING_OUT.with(std::cell::Cell::get)
}
const FONT: usize = 18;

/// Ask the terminal once which graphics protocol it speaks. It reads the
/// reply from stdin, so it must run before the event loop reads input.
pub(crate) fn detect() {
    PICKER.get_or_init(|| {
        // Zellij answers the query itself (Sixel) whatever terminal is behind
        // it, so the picture never shows; keep the text cards there.
        if std::env::var_os("ZELLIJ_SESSION_NAME").is_some() {
            return None;
        }
        Picker::from_query_stdio()
            .ok()
            .filter(|p| p.protocol_type() != ProtocolType::Halfblocks)
    });
}
pub(super) fn available() -> bool {
    matches!(PICKER.get(), Some(Some(_)))
}

pub(super) struct Card {
    pub id: String,
    pub label: String,
    pub color: Color,
    pub selected: bool,
}
pub(super) struct Link {
    pub from: String,
    pub to: String,
    pub label: String,
    pub color: Color,
    pub dashed: bool,
}
pub(super) struct Picture {
    /// What was drawn; a different key means the picture is stale.
    pub key: String,
    pub built: Instant,
    pub protocol: Protocol,
    /// Cards in cells, relative to the picture's top-left corner.
    pub hits: Vec<(String, Rect)>,
}

fn hex(color: Color) -> Hex {
    match color {
        Color::Rgb(r, g, b) => Hex::new(u32::from_be_bytes([r, g, b, 0xff])),
        _ => Hex::new(0x9399b2ff),
    }
}
fn web(color: Color) -> String {
    match color {
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        _ => "#9399b2".into(),
    }
}

/// A card's id with its top-left and bottom-right corners in SVG units.
type CardBox = (String, Point, Point);
/// Lay the graph out left to right and return its SVG with each card's box.
/// `None` for an empty graph, which layout-rs cannot lay out (it panics).
pub(super) fn svg(
    cards: &[Card],
    links: &[Link],
    surface: Color,
    text: Color,
) -> Option<(String, Vec<CardBox>)> {
    if cards.is_empty() {
        return None;
    }
    let mut graph = VisualGraph::new(Orientation::LeftToRight);
    let handles = cards
        .iter()
        .map(|card| {
            let look = StyleAttr::new(
                hex(card.color),
                if card.selected { 4 } else { 2 },
                Some(hex(surface)),
                8,
                FONT,
            );
            let size = pad_shape_scalar(get_size_for_str(&card.label, FONT), 10.);
            let element = Element::create(
                ShapeKind::new_box(&card.label),
                look,
                Orientation::LeftToRight,
                size,
            );
            (card.id.clone(), graph.add_node(element))
        })
        .collect::<Vec<_>>();
    // layout-rs panics on self links, parallel links and some cycles, so it gets
    // one link per pair of cards, pointing down the card order (a DAG); a pair
    // that talks both ways gets arrowheads on both ends.
    let index = |id: &str| handles.iter().position(|(h, _)| h == id);
    let mut pairs = std::collections::BTreeMap::<(usize, usize), (Vec<&Link>, bool, bool)>::new();
    for link in links {
        let (Some(from), Some(to)) = (index(&link.from), index(&link.to)) else {
            continue;
        };
        if from == to {
            continue;
        }
        let pair = pairs.entry((from.min(to), from.max(to))).or_default();
        pair.0.push(link);
        if from < to {
            pair.1 = true;
        } else {
            pair.2 = true;
        }
    }
    for ((from, to), (group, forward, backward)) in pairs {
        let label = group
            .iter()
            .map(|l| l.label.as_str())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" / ");
        let first = group[0];
        let look = StyleAttr::new(hex(first.color), 2, None, 0, FONT - 2);
        let style = if group.iter().all(|l| l.dashed) {
            LineStyleKind::Dashed
        } else {
            LineStyleKind::Normal
        };
        let end = |on: bool| {
            if on {
                LineEndKind::Arrow
            } else {
                LineEndKind::None
            }
        };
        let arrow = Arrow::new(
            end(backward),
            end(forward),
            style,
            &label,
            &look,
            &None,
            &None,
        );
        graph.add_edge(arrow, handles[from].1, handles[to].1);
    }
    let mut writer = SVGWriter::new();
    // layout-rs still asserts on some DAGs; such a graph falls back to text cards.
    LAYING_OUT.with(|on| on.set(true));
    let laid_out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        graph.do_it(false, false, false, &mut writer)
    }));
    LAYING_OUT.with(|on| on.set(false));
    laid_out.ok()?;
    let boxes = handles
        .iter()
        .map(|(id, handle)| {
            let (top_left, bottom_right) = graph.pos(*handle).bbox(false);
            (id.clone(), top_left, bottom_right)
        })
        .collect();
    // layout-rs hardcodes black serif text; follow the theme instead.
    let svg = writer.finalize().replace(
        "font-family: Times, serif;",
        &format!("font-family: monospace; fill: {};", web(text)),
    );
    Some((svg, boxes))
}

/// System fonts, loaded once on first use.
fn fonts() -> &'static usvg::FontdbResolver {
    static FONTS: OnceLock<usvg::FontdbResolver> = OnceLock::new();
    FONTS.get_or_init(|| {
        usvg::FontdbResolver::new(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_system_fonts();
            // fontdb maps `monospace` to Courier New, which Linux rarely has.
            let family = db
                .faces()
                .find(|face| face.monospaced)
                .and_then(|face| face.families.first())
                .map(|(name, _)| name.clone());
            if let Some(family) = family {
                db.set_monospace_family(family);
            }
            db
        })
    })
}

/// Render the graph to fit `area` (in cells). `None` when the terminal has no
/// graphics protocol or the SVG cannot be drawn.
pub(super) fn build(
    key: String,
    cards: &[Card],
    links: &[Link],
    area: Rect,
    colors: (Color, Color, Color),
) -> Option<Picture> {
    let picker = PICKER.get()?.as_ref()?;
    let (base, surface, text) = colors;
    let (svg, boxes) = svg(cards, links, surface, text)?;
    let resolvers = usvg::Resolvers {
        font: fonts(),
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default(), &resolvers).ok()?;
    let font = picker.font_size();
    let (cell_w, cell_h) = (f32::from(font.width), f32::from(font.height));
    let (width, height) = (
        f32::from(area.width) * cell_w,
        f32::from(area.height) * cell_h,
    );
    let size = tree.size();
    // Never blow a small graph up past 1.5×; it would look pixelated.
    let scale = (width / size.width()).min(height / size.height()).min(1.5);
    let (dx, dy) = (
        (width - size.width() * scale) / 2.,
        (height - size.height() * scale) / 2.,
    );
    let mut pixmap = tiny_skia::Pixmap::new(width as u32, height as u32)?;
    if let Color::Rgb(r, g, b) = base {
        pixmap.fill(tiny_skia::Color::from_rgba8(r, g, b, 255));
    }
    resvg::render(
        &tree,
        tiny_skia::Transform::from_row(scale, 0., 0., scale, dx, dy),
        &mut pixmap.as_mut(),
    );
    let image = image::RgbaImage::from_raw(pixmap.width(), pixmap.height(), pixmap.take())?;
    let protocol = picker
        .new_protocol(image.into(), area.as_size(), Resize::Fit(None))
        .ok()?;
    let cell =
        |px: f64, extent: f32, offset: f32| ((px as f32 * scale + offset) / extent).max(0.) as u16;
    let hits = boxes
        .into_iter()
        .map(|(id, top_left, bottom_right)| {
            let (x, y) = (cell(top_left.x, cell_w, dx), cell(top_left.y, cell_h, dy));
            let right = cell(bottom_right.x, cell_w, dx).max(x + 1);
            let bottom = cell(bottom_right.y, cell_h, dy).max(y + 1);
            (id, Rect::new(x, y, right - x, bottom - y))
        })
        .collect();
    Some(Picture {
        key,
        built: Instant::now(),
        protocol,
        hits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg_empty((surface, text): (Color, Color)) -> bool {
        svg(&[], &[], surface, text).is_none()
    }

    #[test]
    fn layout_places_every_card_and_themes_the_text() {
        let card = |id: &str| Card {
            id: id.into(),
            label: format!("[A] {id}"),
            color: Color::Rgb(1, 2, 3),
            selected: id == "a",
        };
        let link = |from: &str, to: &str| Link {
            from: from.into(),
            to: to.into(),
            label: "A2A 1".into(),
            color: Color::Rgb(4, 5, 6),
            dashed: false,
        };
        let (svg, boxes) = svg(
            &[card("a"), card("b"), card("c")],
            &[link("a", "b"), link("a", "c"), link("a", "missing")],
            Color::Rgb(7, 8, 9),
            Color::Rgb(205, 214, 244),
        )
        .unwrap();
        assert_eq!(boxes.len(), 3);
        let colors = (Color::Rgb(7, 8, 9), Color::Rgb(205, 214, 244));
        assert!(
            svg_empty(colors),
            "an empty map has no picture instead of a panic"
        );
        // Graphs layout-rs asserts on (found by fuzzing) give no picture instead of a panic.
        let cards = (0..11).map(|i| card(&format!("n{i}"))).collect::<Vec<_>>();
        let crashing = [
            (6, 8, "L20"),
            (9, 6, ""),
            (10, 6, ""),
            (6, 2, "L27"),
            (5, 5, "L3"),
            (1, 2, "L21"),
            (10, 0, "L15"),
            (0, 3, "L14"),
            (10, 9, ""),
            (4, 9, ""),
            (0, 6, ""),
            (9, 7, "L0"),
            (0, 9, "L19"),
        ];
        let links = crashing.map(|(f, t, label)| Link {
            label: label.into(),
            dashed: label.is_empty(),
            ..link(&format!("n{f}"), &format!("n{t}"))
        });
        assert!(super::svg(&cards, &links, colors.0, colors.1).is_none());
        // Shapes layout-rs must survive: a lone card, a self link, a cycle.
        for links in [
            vec![],
            vec![link("a", "a")],
            vec![link("a", "b"), link("b", "a")],
        ] {
            let cards = [card("a"), card("b")];
            assert!(super::svg(&cards[..links.len().max(1)], &links, colors.0, colors.1).is_some());
        }
        // Left to right: the source sits left of both targets.
        let x = |id: &str| boxes.iter().find(|(b, _, _)| b == id).unwrap().1.x;
        assert!(x("a") < x("b") && x("a") < x("c"));
        assert!(svg.contains("fill: #cdd6f4") && !svg.contains("Times"));
        assert!(usvg::Tree::from_str(&svg, &usvg::Options::default(), &Default::default()).is_ok());
    }
}
