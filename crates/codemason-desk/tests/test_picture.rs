//! From a frame of the desktop to the picture of the window in it.

use codemason_desk::input::in_frame;
use codemason_desk::picture::{Frame, Order, window_picture, window_png};
use codemason_types::desk::Action;

/// A frame with nothing in it, except `fill` from (`left`, `top`).
fn frame(size: (u32, u32), left: u32, top: u32, window: (u32, u32), fill: [u8; 4]) -> Frame {
    let stride = size.0 as usize * 4;
    let mut bytes = vec![0; stride * size.1 as usize];
    for y in top..top + window.1 {
        for x in left..left + window.0 {
            let at = y as usize * stride + x as usize * 4;
            bytes[at..at + 4].copy_from_slice(&fill);
        }
    }
    Frame {
        width: size.0,
        height: size.1,
        stride,
        order: Order::Bgra,
        bytes,
    }
}

fn read(png: &[u8]) -> image::RgbaImage {
    image::load_from_memory(png).unwrap().to_rgba8()
}

#[test]
fn the_empty_edge_is_cut() {
    // A black window: the colour alone would not tell it from the empty part.
    let frame = frame((1920, 1080), 14, 12, (500, 350), [0, 0, 0, 255]);
    let picture = read(&window_png(&frame).unwrap().unwrap());
    assert_eq!(picture.dimensions(), (500, 350));
}

#[test]
fn a_shadow_is_not_the_window() {
    let mut frame = frame((100, 80), 20, 10, (40, 30), [9, 9, 9, 255]);
    for x in 10..70 {
        frame.bytes[5 * 400 + x * 4 + 3] = 90;
    }
    let picture = read(&window_png(&frame).unwrap().unwrap());
    assert_eq!(picture.dimensions(), (40, 30));
}

#[test]
fn a_frame_with_nothing_in_it_is_none() {
    let frame = frame((64, 48), 0, 0, (0, 0), [0; 4]);
    assert_eq!(window_png(&frame).unwrap(), None);
}

#[test]
fn both_orders_give_the_same_colours() {
    let blue_first = frame((8, 8), 0, 0, (8, 8), [30, 20, 10, 255]);
    let mut red_first = frame((8, 8), 0, 0, (8, 8), [10, 20, 30, 255]);
    red_first.order = Order::Rgba;
    for frame in [blue_first, red_first] {
        let picture = read(&window_png(&frame).unwrap().unwrap());
        assert_eq!(picture.get_pixel(0, 0).0, [10, 20, 30, 255]);
    }
}

#[test]
fn without_transparency_the_whole_frame_is_the_window() {
    let mut frame = frame((8, 6), 2, 2, (2, 2), [30, 20, 10, 0]);
    frame.order = Order::Bgrx;
    let picture = read(&window_png(&frame).unwrap().unwrap());
    assert_eq!(picture.dimensions(), (8, 6));
    assert_eq!(picture.get_pixel(2, 2).0, [10, 20, 30, 255]);
}

#[test]
fn a_stride_wider_than_the_row_is_right() {
    let narrow = frame((4, 4), 1, 1, (2, 2), [30, 20, 10, 255]);
    let mut wide = narrow.clone();
    wide.stride = 24;
    wide.bytes = narrow
        .bytes
        .chunks(16)
        .flat_map(|row| row.iter().copied().chain([255; 8]))
        .collect();
    assert_eq!(window_png(&wide).unwrap(), window_png(&narrow).unwrap());
}

#[test]
fn a_frame_with_too_few_bytes_is_an_error() {
    let mut short = frame((4, 4), 0, 0, (4, 4), [1, 1, 1, 255]);
    short.bytes.pop();
    assert!(window_png(&short).is_err());
    let mut thin = frame((4, 4), 0, 0, (4, 4), [1, 1, 1, 255]);
    thin.stride = 8;
    assert!(window_png(&thin).is_err());
    let huge = Frame {
        width: u32::MAX,
        height: u32::MAX,
        stride: usize::MAX,
        order: Order::Bgra,
        bytes: Vec::new(),
    };
    assert!(window_png(&huge).is_err());
}

#[test]
fn a_click_in_the_picture_lands_on_the_same_point_of_the_frame() {
    let frame = frame((1920, 1080), 14, 12, (500, 350), [0, 0, 0, 255]);
    let picture = window_picture(&frame).unwrap().unwrap();
    assert_eq!(picture.origin, (14, 12));
    let click = in_frame(Action::Click { x: 100, y: 50 }, picture.origin);
    assert_eq!(click, Action::Click { x: 114, y: 62 });
    let scroll = Action::Scroll { notches: 2 };
    assert_eq!(in_frame(scroll.clone(), picture.origin), scroll);
}

#[test]
fn the_point_of_an_aimed_action_is_moved_to_the_frame_too() {
    let aimed = |x, y| {
        let action = Box::new(Action::Key { name: "Tab".into() });
        Action::At { x, y, action }
    };
    assert_eq!(in_frame(aimed(3, 4), (14, 12)), aimed(17, 16));
}
