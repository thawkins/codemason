//! One frame of a capture session, through PipeWire.
//!
//! Each look connects anew: the desktop then sends the window as it is now, and
//! nothing is received between looks.
//!
//! Dependencies: `pipewire`, which links the system library of that name.

use std::cell::RefCell;
use std::io::Cursor;
use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, ensure};
use codemason_desk::picture::{Frame, Order};
use pipewire as pw;
use pw::spa::buffer::Data;
use pw::spa::param::ParamType;
use pw::spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use pw::spa::param::video::{VideoFormat, VideoInfoRaw};
use pw::spa::pod::serialize::PodSerializer;
use pw::spa::pod::{Pod, Value, object, property};
use pw::spa::utils::{Direction, Fraction, Rectangle, SpaTypes};
use pw::stream::{StreamFlags, StreamState};

/// How long the desktop has to send a frame.
const PATIENCE: Duration = Duration::from_secs(10);

/// The longest side of a frame that is asked for.
const MAX_SIDE: u32 = 16_384;

/// What came of the look, set once.
type Outcome = Rc<RefCell<Option<Result<Frame>>>>;

/// Receive one frame. Blocks, for [`PATIENCE`] at most.
///
/// # Arguments
///
/// * `remote` - the connection that the portal opened.
/// * `node` - the window's stream.
///
/// # Errors
///
/// PipeWire refuses, or no frame comes in time.
pub fn one_frame(remote: OwnedFd, node: u32) -> Result<Frame> {
    pw::init();
    let main_loop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main_loop, None)?;
    let core = context.connect_fd_rc(remote, None)?;
    let outcome: Outcome = Rc::default();
    let finish = {
        let (outcome, main_loop) = (Rc::clone(&outcome), main_loop.clone());
        Rc::new(move |result: Result<Frame>| {
            outcome.borrow_mut().get_or_insert(result);
            main_loop.quit();
        })
    };

    let stream = pw::stream::StreamBox::new(
        &core,
        "cdmn-desk",
        pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )?;
    let _listener = stream
        .add_local_listener_with_user_data(VideoInfoRaw::default())
        .state_changed({
            let finish = Rc::clone(&finish);
            move |_, _, _, state| {
                if let StreamState::Error(reason) = state {
                    finish(Err(anyhow!("the capture failed: {reason}")));
                }
            }
        })
        .param_changed({
            let finish = Rc::clone(&finish);
            move |_, format, id, param| {
                if id == ParamType::Format.as_raw()
                    && let Some(param) = param
                    && let Err(error) = format.parse(param)
                {
                    finish(Err(anyhow!(
                        "the format of the picture is unknown: {error}"
                    )));
                }
            }
        })
        .process({
            let finish = Rc::clone(&finish);
            move |stream, format| {
                if let Some(mut buffer) = stream.dequeue_buffer()
                    && let Some(frame) = frame_of(buffer.datas_mut(), format)
                {
                    finish(frame);
                }
            }
        })
        .register()?;

    let format = wanted_format()?;
    let pod = Pod::from_bytes(&format).context("the format cannot be written")?;
    stream.connect(
        Direction::Input,
        Some(node),
        StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
        &mut [pod],
    )?;

    let timer = main_loop.loop_().add_timer({
        let finish = Rc::clone(&finish);
        move |_| finish(Err(anyhow!("the desktop sent no picture in time")))
    });
    timer.update_timer(Some(PATIENCE), None).into_result()?;
    main_loop.run();

    let result = outcome.borrow_mut().take();
    result.unwrap_or_else(|| Err(anyhow!("the capture ended without a picture")))
}

/// The frame in `datas`, or `None` when the buffer carries none.
fn frame_of(datas: &mut [Data], format: &VideoInfoRaw) -> Option<Result<Frame>> {
    let data = datas.first_mut()?;
    let (offset, size, stride) = {
        let chunk = data.chunk();
        (chunk.offset(), chunk.size(), chunk.stride())
    };
    // The desktop also sends buffers that only say where the pointer is.
    if size == 0 {
        return None;
    }
    Some(copy_frame(
        data,
        format,
        offset as usize,
        size as usize,
        stride,
    ))
}

/// Copy a frame out of the memory shared with the desktop.
fn copy_frame(
    data: &mut Data,
    format: &VideoInfoRaw,
    offset: usize,
    size: usize,
    stride: i32,
) -> Result<Frame> {
    let order = match format.format() {
        VideoFormat::BGRA => Order::Bgra,
        VideoFormat::RGBA => Order::Rgba,
        VideoFormat::BGRx => Order::Bgrx,
        VideoFormat::RGBx => Order::Rgbx,
        other => return Err(anyhow!("the format {other:?} of the picture is unknown")),
    };
    ensure!(stride > 0, "the desktop gave an incomplete picture");
    let bytes = data
        .data()
        .and_then(|memory| memory.get(offset..offset.checked_add(size)?))
        .context("the picture is not in shared memory")?
        .to_vec();
    Ok(Frame {
        width: format.size().width,
        height: format.size().height,
        stride: usize::try_from(stride)?,
        order,
        bytes,
    })
}

/// What the desktop may send, written for PipeWire. The formats with opacity come
/// first, because the window is found by it. No kind of graphics memory is named,
/// so the frame comes in shared memory.
fn wanted_format() -> Result<Vec<u8>> {
    let wanted = object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        property!(FormatProperties::MediaType, Id, MediaType::Video),
        property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRA,
            VideoFormat::BGRA,
            VideoFormat::RGBA,
            VideoFormat::BGRx,
            VideoFormat::RGBx
        ),
        property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            Rectangle {
                width: 1920,
                height: 1080
            },
            Rectangle {
                width: 1,
                height: 1
            },
            Rectangle {
                width: MAX_SIDE,
                height: MAX_SIDE
            }
        ),
        property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            Fraction { num: 0, denom: 1 },
            Fraction { num: 0, denom: 1 },
            Fraction { num: 240, denom: 1 }
        ),
    );
    let (cursor, _) = PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(wanted))
        .map_err(|error| anyhow!("the format cannot be written: {error}"))?;
    Ok(cursor.into_inner())
}
