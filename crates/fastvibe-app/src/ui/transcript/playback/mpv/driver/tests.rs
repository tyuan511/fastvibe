//! Exercises the actual decoder and frame bytes without opening a window or audio device.
use super::{MediaFile, Player, Sample};
use std::{
    fs,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

fn file(name: &str, contents: &[u8]) -> Arc<MediaFile> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    fs::write(&path, contents).unwrap();
    Arc::new(MediaFile {
        path,
        bytes: contents.len() as u64,
        _scratch: Some(dir),
    })
}

fn wait_until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() {
        assert!(Instant::now() < deadline, "decoder timeout");
        thread::sleep(Duration::from_millis(5));
    }
}

fn wait_for(player: &Player, condition: impl Fn(Sample) -> bool) {
    wait_until(|| {
        let sample = player.sample();
        assert!(sample.status >= 0, "{}", player.error());
        condition(sample)
    })
}

#[test]
#[ignore = "requires libmpv 2 with the software renderer"]
fn software_video_has_an_oriented_poster_seeks_replays_and_releases_the_file() {
    let (w, h) = (64, 32);
    let mut input = format!("YUV4MPEG2 W{w} H{h} F25:1 Ip A1:1 C420jpeg\n").into_bytes();
    let mut frame = b"FRAME\n".to_vec();
    for (length, top, bottom) in [(w * h, 81, 41), (w * h / 4, 90, 240), (w * h / 4, 240, 110)] {
        frame.extend(std::iter::repeat_n(top, length / 2));
        frame.extend(std::iter::repeat_n(bottom, length / 2));
    }
    for _ in 0..50 {
        input.extend_from_slice(&frame);
    }
    let media = file("片段 #1.y4m", &input);
    let path = media.path.clone();
    let player = Player::open(media, true).unwrap();
    wait_for(&player, |s| s.status == 1 && (s.duration - 2.).abs() < 0.1);
    let mut first = None;
    wait_until(|| {
        if let Some(frame) = player.next_bitmap() {
            let top = &frame.bytes[(w * 4 + w / 2) * 4..][..4];
            let bottom = &frame.bytes[(w * (h - 4) + w / 2) * 4..][..4];
            if top[2] > 175 && bottom[0] > 175 {
                assert!(top[0] < 65 && bottom[2] < 65);
                assert_eq!([top[3], bottom[3]], [255, 255]);
                first = Some(frame);
            }
        }
        first.is_some()
    });
    assert_eq!(first.map(|f| (f.width, f.height)), Some((64, 32)));
    assert!(!player.sample().playing);
    player.seek(0.8);
    wait_for(&player, |s| !s.seeking && (s.position - 0.8).abs() < 0.12);
    player.mute(false);
    player.rate(1.5);
    wait_for(&player, |s| s.playing && s.position > 1.);
    player.rate(0.);
    wait_for(&player, |s| !s.seeking && !s.playing);
    player.rate(2.);
    wait_for(&player, |s| {
        !s.playing && (s.position - s.duration).abs() < 0.05
    });
    player.seek(0.);
    player.rate(1.);
    wait_for(&player, |s| {
        s.playing && s.position > 0.05 && s.position < 0.5
    });
    drop(player);
    wait_until(|| !path.exists());
}

#[test]
#[ignore = "requires libmpv 2"]
fn software_decoder_reads_audio_duration_and_reports_damaged_media() {
    let frames = 8_000u32;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + frames * 2).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(frames.to_le_bytes());
    wav.extend((frames * 2).to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend((frames * 2).to_le_bytes());
    wav.resize(44 + frames as usize * 2, 0);
    let audio = Player::open(file("声音.wav", &wav), false).unwrap();
    wait_for(&audio, |s| s.status == 1 && (s.duration - 1.).abs() < 0.01);
    assert!(audio.next_bitmap().is_none());
    let broken = Player::open(file("bad.mp4", b"not media"), true).unwrap();
    wait_until(|| broken.sample().status < 0);
    assert!(!broken.error().is_empty());
}

#[test]
fn rotations_map_corner_pixels_without_changing_their_colors() {
    use super::{Bitmap, Rotation};
    for (angle, width, height, order) in [
        (0, 3, 2, [1, 2, 3, 4, 5, 6]),
        (90, 2, 3, [4, 1, 5, 2, 6, 3]),
        (180, 3, 2, [6, 5, 4, 3, 2, 1]),
        (-90, 2, 3, [3, 6, 2, 5, 1, 4]),
    ] {
        let source = Bitmap {
            width: 3,
            height: 2,
            bytes: (1..=6).flat_map(|n| [n, 0, 0, 255]).collect(),
        };
        let frame = Rotation::from_degrees(angle).apply(source);
        assert_eq!((frame.width, frame.height), (width, height));
        assert_eq!(
            frame.bytes,
            order
                .into_iter()
                .flat_map(|n| [n, 0, 0, 255])
                .collect::<Vec<_>>()
        );
    }
}

#[test]
#[ignore = "requires libmpv 2 with H.264 decoding"]
fn rotated_video_metadata_turns_the_frame_before_display() {
    // A generated 64x32 clip with red above blue and a 90-degree display matrix.
    let clip = include_bytes!("testdata/quarter-turn.mp4");
    let p = Player::open(file("portrait.mp4", clip), true).unwrap();
    wait_for(&p, |s| s.status == 1 && s.width == 32. && s.height == 64.);
    wait_until(|| {
        p.next_bitmap().is_some_and(|f| {
            if (f.width, f.height) != (32, 64) {
                return false;
            }
            let left = &f.bytes[(32 * 32 + 4) * 4..][..4];
            let right = &f.bytes[(32 * 32 + 28) * 4..][..4];
            left[2] > 175 && left[0] < 65 && right[0] > 175 && right[2] < 65
        })
    });
}
