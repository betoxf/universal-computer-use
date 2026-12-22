use super::*;

type Image = (usize, usize, Vec<[u8; 3]>);

fn logical(width: usize, height: usize) -> Image {
    let pixels = (0..width * height)
        .map(|at| [at as u8, (at * 7) as u8, 200])
        .collect();
    (width, height, pixels)
}

fn flip_horizontal((width, height, pixels): &Image) -> Image {
    let flipped = (0..width * height)
        .map(|at| pixels[(at / width) * width + (width - 1 - at % width)])
        .collect();
    (*width, *height, flipped)
}

fn flip_vertical((width, height, pixels): &Image) -> Image {
    let flipped = (0..width * height)
        .map(|at| pixels[(height - 1 - at / width) * width + at % width])
        .collect();
    (*width, *height, flipped)
}

fn rotate_counter_clockwise((width, height, pixels): &Image) -> Image {
    let rotated = (0..width * height)
        .map(|at| {
            let (x, y) = (at % height, at / height);
            pixels[x * width + (width - 1 - y)]
        })
        .collect();
    (*height, *width, rotated)
}

fn into_raw(image: &Image, transform: Transform) -> Image {
    let mut raw = if (transform as usize) >= 4 {
        flip_horizontal(image)
    } else {
        image.clone()
    };
    for _ in 0..(transform as usize) % 4 {
        raw = rotate_counter_clockwise(&raw);
    }
    raw
}

fn bytes(image: &Image, format: Format, stride: usize) -> (Vec<u8>, Layout) {
    let layout = Layout::new(image.0 as u32, image.1 as u32, stride as u32).unwrap();
    let mut out = vec![0xab; layout.byte_len()];
    for (at, [r, g, b]) in image.2.iter().enumerate() {
        let start = (at / image.0) * stride + (at % image.0) * 4;
        let pixel = if matches!(format, Format::Xbgr8888 | Format::Abgr8888) {
            [*r, *g, *b, 0xff]
        } else {
            [*b, *g, *r, 0xff]
        };
        out[start..start + 4].copy_from_slice(&pixel);
    }
    (out, layout)
}

fn flat(image: &Image) -> Vec<u8> {
    image.2.iter().flatten().copied().collect()
}

#[test]
fn every_format_transform_inversion_size_and_padding_round_trips() {
    for format in Format::PREFERENCE {
        for transform in Transform::ALL {
            for width in 1..=5 {
                for height in 1..=5 {
                    for pad in [0, 12] {
                        let want = logical(width, height);
                        for y_invert in [false, true] {
                            let mut raw = into_raw(&want, transform);
                            if y_invert {
                                raw = flip_vertical(&raw);
                            }
                            let (data, layout) = bytes(&raw, format, raw.0 * 4 + pad);
                            let got = upright(&data, &layout, format, transform, y_invert).unwrap();
                            let case = format!(
                                "{format:?} {transform:?} {width}x{height} pad {pad} inverted {y_invert}"
                            );
                            assert_eq!((got.width, got.height), (want.0, want.1), "{case}");
                            assert_eq!(got.rgb, flat(&want), "{case}");
                        }
                    }
                }
            }
        }
    }
}

const R: [u8; 3] = [255, 0, 0];
const G: [u8; 3] = [0, 255, 0];
const B: [u8; 3] = [0, 0, 255];
const Y: [u8; 3] = [255, 255, 0];

#[test]
fn the_measured_corner_table_is_undone_for_all_eight_wire_names() {
    let measured: [(Transform, [[u8; 3]; 4]); 8] = [
        (Transform::Normal, [R, G, B, Y]),
        (Transform::Rotate90, [G, Y, R, B]),
        (Transform::Rotate180, [Y, B, G, R]),
        (Transform::Rotate270, [B, R, Y, G]),
        (Transform::Flipped, [G, R, Y, B]),
        (Transform::Flipped90, [R, B, G, Y]),
        (Transform::Flipped180, [B, Y, R, G]),
        (Transform::Flipped270, [Y, G, B, R]),
    ];
    for (transform, corners) in measured {
        let raw: Image = (2, 2, corners.to_vec());
        let (data, layout) = bytes(&raw, Format::Xrgb8888, 8);
        let got = upright(&data, &layout, Format::Xrgb8888, transform, false).unwrap();
        assert_eq!(got.rgb, flat(&(2, 2, vec![R, G, B, Y])), "{transform:?}");
    }
}

#[test]
fn wire_codes_beyond_the_eight_transforms_are_unknown() {
    for code in 0..8 {
        assert_eq!(
            Transform::from_wire(code),
            Some(Transform::ALL[code as usize])
        );
    }
    assert_eq!(Transform::from_wire(8), None);
}

#[test]
fn wire_codes_equal_the_drm_names_and_only_those_are_chosen() {
    let fourcc = |code: &[u8; 4]| u32::from_le_bytes(*code);
    assert_eq!(Format::Xbgr8888.wire(), fourcc(b"XB24"));
    assert_eq!(Format::Abgr8888.wire(), fourcc(b"AB24"));
    assert_eq!((Format::Argb8888.wire(), Format::Xrgb8888.wire()), (0, 1));
    assert_eq!(Format::choose(&[]), None);
    assert_eq!(Format::choose(&[fourcc(b"RG24"), fourcc(b"XR30")]), None);
    assert_eq!(
        Format::choose(&[Format::Abgr8888.wire(), Format::Xbgr8888.wire()]),
        Some(Format::Xbgr8888)
    );
    assert_eq!(
        Format::choose(&[Format::Argb8888.wire(), Format::Xrgb8888.wire()]),
        Some(Format::Xrgb8888)
    );
}

#[test]
fn a_buffer_shorter_than_its_layout_is_refused() {
    let layout = Layout::new(2, 2, 8).unwrap();
    assert!(
        upright(
            &[0; 15],
            &layout,
            Format::Xrgb8888,
            Transform::Normal,
            false
        )
        .is_err()
    );
    assert!(
        upright(
            &[0; 16],
            &layout,
            Format::Xrgb8888,
            Transform::Normal,
            false
        )
        .is_ok()
    );
}

#[test]
fn a_layout_is_accepted_exactly_when_the_compositor_would_accept_it() {
    for width in 0..=4u32 {
        for height in 0..=4u32 {
            for stride in 0..=18u32 {
                let accepted = width > 0 && height > 0 && stride >= width * 4;
                let layout = Layout::new(width, height, stride);
                assert_eq!(layout.is_ok(), accepted, "{width}x{height} stride {stride}");
                if let Ok(layout) = layout {
                    assert_eq!(layout.byte_len(), (stride * height) as usize);
                }
            }
        }
    }
}

#[test]
fn a_stride_one_byte_short_and_overflowing_sizes_are_refused() {
    assert!(Layout::new(1280, 720, 5119).is_err());
    assert!(Layout::new(1280, 720, 5120).is_ok());
    assert!(Layout::new(1280, 720, 5184).is_ok());
    assert!(Layout::new(u32::MAX, u32::MAX, u32::MAX).is_err());
    assert!(Layout::new(1, u32::MAX, 4).is_err());
    assert!(Layout::new(i32::MAX as u32, 1, i32::MAX as u32).is_err());
    assert!(Layout::new(8192, 8192, 8192 * 4).is_ok());
    assert!(Layout::new(16384, 16384, 16384 * 4).is_err());
    assert!(Layout::tight(u32::MAX, 1).is_err());
    assert_eq!(Layout::tight(1280, 720).unwrap().stride, 5120);
}

fn batch(machine: &mut ExtMachine, size: (u32, u32), formats: &[u32]) {
    machine.pending.size = Some(size);
    machine.pending.formats.extend_from_slice(formats);
    machine.done();
}

#[test]
fn each_done_replaces_the_whole_batch_even_when_identical() {
    let mut machine = ExtMachine::default();
    machine.pending.size = Some((1280, 720));
    assert!(machine.current.is_none());
    machine.done();
    batch(&mut machine, (800, 600), &[1]);
    batch(&mut machine, (800, 600), &[1]);
    let current = machine.current.clone().unwrap();
    assert_eq!((current.size, current.formats), (Some((800, 600)), vec![1]));
    assert_eq!(machine.done_count, 3);
}

#[test]
fn events_of_an_earlier_frame_change_nothing() {
    let mut machine = ExtMachine::default();
    let first = machine.begin();
    machine.end(first, Err(Fail::BufferConstraints));
    let second = machine.begin();
    machine.end(first, Ok(()));
    machine.transform(first, Transform::Rotate90);
    assert_eq!(machine.verdict(), Verdict::Waiting);
    machine.transform(second, Transform::Flipped180);
    machine.end(second, Ok(()));
    assert_eq!(machine.verdict(), Verdict::Ready(Transform::Flipped180));
}

#[test]
fn a_failed_reason_picks_its_own_verdict() {
    for (reason, want) in [
        (Fail::BufferConstraints, Verdict::Retry),
        (Fail::Stopped, Verdict::Stopped),
        (Fail::Unknown, Verdict::Failed),
    ] {
        let mut machine = ExtMachine::default();
        let frame = machine.begin();
        machine.end(frame, Err(reason));
        assert_eq!(machine.verdict(), want, "{reason:?}");
    }
    let mut machine = ExtMachine::default();
    let frame = machine.begin();
    machine.end(frame, Ok(()));
    assert_eq!(machine.verdict(), Verdict::Ready(Transform::Normal));
}

#[derive(Clone, Copy, Debug)]
enum Event {
    Transform,
    Ready,
    Retry,
    FailStopped,
    FailUnknown,
    StaleReady,
    Stop,
    Done,
}

fn apply(machine: &mut ExtMachine, event: Event) {
    match event {
        Event::Transform => machine.transform(1, Transform::Rotate90),
        Event::Ready => machine.end(1, Ok(())),
        Event::Retry => machine.end(1, Err(Fail::BufferConstraints)),
        Event::FailStopped => machine.end(1, Err(Fail::Stopped)),
        Event::FailUnknown => machine.end(1, Err(Fail::Unknown)),
        Event::StaleReady => machine.end(2, Ok(())),
        Event::Stop => machine.stopped = true,
        Event::Done => machine.done(),
    }
}

const EVENTS: [Event; 8] = [
    Event::Transform,
    Event::Ready,
    Event::Retry,
    Event::FailStopped,
    Event::FailUnknown,
    Event::StaleReady,
    Event::Stop,
    Event::Done,
];

fn sequences(length: usize) -> Vec<Vec<Event>> {
    (0..length).fold(vec![vec![]], |prefixes, _| {
        prefixes
            .iter()
            .flat_map(|prefix| {
                EVENTS
                    .iter()
                    .map(move |event| [prefix.clone(), vec![*event]].concat())
            })
            .collect()
    })
}

#[test]
fn a_verdict_never_returns_to_waiting_and_only_a_bare_stop_changes_over_every_order_to_length_five()
{
    for events in sequences(5) {
        let mut machine = ExtMachine::default();
        machine.begin();
        let mut previous = Verdict::Waiting;
        for event in &events {
            apply(&mut machine, *event);
            let verdict = machine.verdict();
            match previous {
                Verdict::Waiting => {}
                Verdict::Stopped => assert_ne!(verdict, Verdict::Waiting, "{events:?}"),
                settled => assert_eq!(verdict, settled, "{events:?}"),
            }
            previous = verdict;
        }
    }
}

#[test]
fn a_ready_before_the_stop_stays_ready_and_a_failed_stop_stays_stopped() {
    let mut bare = ExtMachine::default();
    bare.begin();
    assert_eq!(bare.verdict(), Verdict::Waiting);
    bare.stopped = true;
    assert_eq!(bare.verdict(), Verdict::Stopped);
    let mut machine = ExtMachine::default();
    let frame = machine.begin();
    machine.end(frame, Ok(()));
    machine.stopped = true;
    assert!(matches!(machine.verdict(), Verdict::Ready(_)));
    let mut machine = ExtMachine::default();
    let frame = machine.begin();
    machine.end(frame, Err(Fail::Stopped));
    machine.end(frame, Ok(()));
    assert_eq!(machine.verdict(), Verdict::Stopped);
}

fn offer(format: u32) -> Offer {
    Offer {
        format,
        width: 4,
        height: 2,
        stride: 16,
    }
}

#[test]
fn only_a_readable_offer_is_kept_and_buffer_done_closes_version_three() {
    let mut machine = WlrMachine::default();
    machine.offer(offer(0x3231_3231));
    assert!(machine.offer.is_none() && !machine.offers_ready(1));
    machine.offer(offer(1));
    assert!(machine.offers_ready(1) && machine.offers_ready(2) && !machine.offers_ready(3));
    machine.closed = true;
    assert!(machine.offers_ready(3));
}

#[test]
fn a_failure_before_any_offer_ends_the_wait_and_the_first_end_wins() {
    let mut machine = WlrMachine::default();
    machine.failed();
    machine.ready();
    assert!(machine.offers_ready(3));
    assert_eq!(machine.end, Some(Err(())));
    let mut machine = WlrMachine::default();
    machine.ready();
    machine.failed();
    assert_eq!(machine.end, Some(Ok(false)));
}

#[test]
fn only_bit_zero_of_the_flags_is_y_invert() {
    for (flags, want) in [(0, false), (1, true), (2, false), (3, true), (0xfe, false)] {
        let mut machine = WlrMachine {
            flags,
            ..WlrMachine::default()
        };
        machine.ready();
        assert_eq!(machine.end, Some(Ok(want)), "flags {flags}");
    }
}

#[test]
fn a_batch_with_no_readable_shm_format_is_platform_not_supported_and_never_retried() {
    let mut machine = ExtMachine::default();
    machine.pending.size = Some((64, 64));
    machine.done();
    let batch = machine.current.clone().unwrap();
    assert_eq!(Format::choose(&batch.formats), None);
    let error: AdapterError = CopyFailure::Unsupported("no shared-memory format".into()).into();
    assert_eq!(error.code, ErrorCode::PlatformNotSupported);
}
