use std::{
    fs::File,
    io::{BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
    time::SystemTime,
};

use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use image::{
    codecs::{gif::GifDecoder, jpeg::JpegEncoder, png::PngDecoder, webp::WebPDecoder},
    metadata::Orientation,
    AnimationDecoder, DynamicImage, GenericImageView, ImageReader,
};
use nom_exif::{ExifTag, TrackInfoTag};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;
use walkdir::WalkDir;

use crate::{
    catalog::{DiscoveredMedia, KnownFile},
    domain::{EmbeddingTransform, MediaType, VisualKind},
    error::{RecallError, Result},
};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaRuntimeInfo {
    pub available: bool,
    pub version: Option<String>,
    pub license: Option<String>,
    pub origin: Option<&'static str>,
    pub failed_component: Option<String>,
    pub reinstall_required: bool,
}

pub struct MediaAnalysis {
    pub camera: Option<String>,
    pub captured_at: DateTime<FixedOffset>,
    pub duration_seconds: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub thumbnail_path: Option<PathBuf>,
    pub preview_path: Option<PathBuf>,
    pub visual_kind: VisualKind,
    pub frame_count: Option<u32>,
    pub embedding_mime_type: String,
    pub embedding_transform: EmbeddingTransform,
    pub embedding_duration_seconds: Option<f64>,
    pub embedding_truncated: bool,
    pub embedding_inputs: Vec<MediaEmbeddingInput>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub year: Option<i32>,
    pub audio_codec: Option<String>,
    pub sample_rate: Option<u32>,
    pub channel_count: Option<u32>,
    pub bit_rate: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct MediaEmbeddingInput {
    pub path: PathBuf,
    pub mime_type: String,
    pub representation: &'static str,
    pub source_role: &'static str,
    pub modality: &'static str,
    pub scope: &'static str,
    pub ordinal: u32,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub transform: EmbeddingTransform,
    pub cleanup: bool,
}

const MAX_VIDEO_EMBEDDING_SECONDS: f64 = 120.0;
const VIDEO_EMBEDDING_STRIDE_SECONDS: f64 = 115.0;
const MAX_AUDIO_EMBEDDING_SECONDS: f64 = 180.0;
const AUDIO_EMBEDDING_STRIDE_SECONDS: f64 = 175.0;
const MAX_ORIGINAL_IMAGE_EMBEDDING_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ORIGINAL_VIDEO_EMBEDDING_BYTES: u64 = 18 * 1024 * 1024;
const MAX_ORIGINAL_AUDIO_EMBEDDING_BYTES: u64 = 4 * 1024 * 1024;
const MAX_STILL_EMBEDDING_DIMENSION: u32 = 1_536;
const STILL_EMBEDDING_JPEG_QUALITY: u8 = 86;
const VIDEO_EMBEDDING_BIT_RATE: &str = "1M";
pub const EMBEDDING_STRATEGY_VERSION: u32 = 2;
const MAX_ANIMATION_FRAMES_TO_INSPECT: usize = 10_000;

pub struct Discovery {
    pub candidates: Vec<Result<DiscoveredMedia>>,
    pub complete: bool,
}

#[cfg(test)]
pub fn discover(root: &Path, cancellation: &CancellationToken) -> Discovery {
    discover_with_known(root, cancellation, &std::collections::HashMap::new())
}

pub fn discover_with_known(
    root: &Path,
    cancellation: &CancellationToken,
    known: &std::collections::HashMap<PathBuf, KnownFile>,
) -> Discovery {
    let started = std::time::Instant::now();
    let mut candidates = Vec::new();
    let mut complete = true;
    for entry in WalkDir::new(root).follow_links(false) {
        if cancellation.is_cancelled() {
            complete = false;
            break;
        }
        match entry {
            Ok(entry) if entry.file_type().is_file() => {
                if let Some(candidate) = classify(root, entry.path(), known) {
                    if candidate.is_err() {
                        complete = false;
                    }
                    candidates.push(candidate);
                }
            }
            Ok(_) => {}
            Err(error) => {
                complete = false;
                candidates.push(Err(RecallError::Filesystem(std::io::Error::other(error))));
            }
        }
    }
    let discovery = Discovery {
        candidates,
        complete,
    };
    tracing::debug!(
        elapsed_ms = started.elapsed().as_millis(),
        known_count = known.len(),
        candidate_count = discovery.candidates.len(),
        complete = discovery.complete,
        "filesystem media discovery walk finished"
    );
    discovery
}

pub fn analyze(
    path: &Path,
    media_type: MediaType,
    source_format: &str,
    thumbnail_directory: &Path,
    id: uuid::Uuid,
    ffmpeg_path: Option<&Path>,
    cancellation: &CancellationToken,
) -> Result<MediaAnalysis> {
    let started = std::time::Instant::now();
    let result = match media_type {
        MediaType::Image => analyze_image(
            path,
            source_format,
            thumbnail_directory,
            id,
            ffmpeg_path,
            cancellation,
        ),
        MediaType::Video => analyze_video(
            path,
            source_format,
            thumbnail_directory,
            id,
            ffmpeg_path.ok_or_else(|| {
                RecallError::UnsupportedMedia(
                    "Video indexing requires the bundled FFmpeg executable".into(),
                )
            })?,
            cancellation,
        ),
        MediaType::Audio => analyze_audio(
            path,
            source_format,
            thumbnail_directory,
            id,
            ffmpeg_path.ok_or_else(|| {
                RecallError::UnsupportedMedia(
                    "Audio indexing requires the bundled FFmpeg executable".into(),
                )
            })?,
            cancellation,
        ),
    };
    match &result {
        Ok(analysis) => tracing::debug!(
            media_id = %id,
            media_type = media_type.as_str(),
            source_format,
            elapsed_ms = started.elapsed().as_millis(),
            visual_kind = analysis.visual_kind.as_str(),
            embedding_inputs = analysis.embedding_inputs.len(),
            "media preparation finished"
        ),
        Err(error) => tracing::warn!(
            media_id = %id,
            media_type = media_type.as_str(),
            source_format,
            elapsed_ms = started.elapsed().as_millis(),
            error = %error,
            "media preparation failed"
        ),
    }
    result
}

fn analyze_image(
    path: &Path,
    source_format: &str,
    thumbnail_directory: &Path,
    id: uuid::Uuid,
    ffmpeg_path: Option<&Path>,
    cancellation: &CancellationToken,
) -> Result<MediaAnalysis> {
    let metadata = image_metadata(path);
    std::fs::create_dir_all(thumbnail_directory)?;
    let (visual_kind, frame_count, animation_duration) =
        animation_metrics(path, source_format, ffmpeg_path)?;
    let mut preview_path = None;
    let mut image = match decode_image(path) {
        Ok(image) => image,
        Err(decode_error) => {
            let ffmpeg_path = ffmpeg_path.ok_or_else(|| {
                RecallError::UnsupportedMedia(format!(
                    "{source_format} decoding requires the bundled FFmpeg executable: {decode_error}"
                ))
            })?;
            let generated = thumbnail_directory.join(format!("{id}.preview.jpg"));
            let temporary = thumbnail_directory.join(format!("{id}.preview.tmp.jpg"));
            render_still_with_ffmpeg(ffmpeg_path, path, &temporary, cancellation)?;
            replace_file(&temporary, &generated)?;
            let decoded = decode_image(&generated)?;
            preview_path = Some(generated);
            decoded
        }
    };
    if let Some(orientation) = metadata.orientation.and_then(Orientation::from_exif) {
        image.apply_orientation(orientation);
    }
    let (width, height) = image.dimensions();
    let thumbnail = image.thumbnail(512, 512).to_rgb8();
    let thumbnail_path = thumbnail_directory.join(format!("{id}.jpg"));
    let temporary_thumbnail = thumbnail_directory.join(format!("{id}.image.tmp.jpg"));
    write_jpeg(
        &temporary_thumbnail,
        &DynamicImage::ImageRgb8(thumbnail),
        84,
    )?;
    replace_file(&temporary_thumbnail, &thumbnail_path)?;

    let original_mime = mime_guess::from_path(path)
        .first_or_octet_stream()
        .to_string();
    let original_size = std::fs::metadata(path)?.len();
    let (embedding_path, embedding_mime_type, embedding_transform, cleanup_embedding_path) =
        if visual_kind == VisualKind::Animation {
            let ffmpeg_path = ffmpeg_path.ok_or_else(|| {
                RecallError::UnsupportedMedia(
                    "Animated-image indexing requires the bundled FFmpeg executable".into(),
                )
            })?;
            let clip = thumbnail_directory.join(format!("{id}.embedding.mp4"));
            let temporary_clip = thumbnail_directory.join(format!("{id}.embedding.tmp.mp4"));
            transcode_to_mp4(
                ffmpeg_path,
                path,
                &temporary_clip,
                Some(MAX_VIDEO_EMBEDDING_SECONDS),
                cancellation,
            )?;
            replace_file(&temporary_clip, &clip)?;
            (
                clip,
                "video/mp4".to_string(),
                EmbeddingTransform::AnimationTranscode,
                true,
            )
        } else if matches!(original_mime.as_str(), "image/jpeg" | "image/png")
            && original_size <= MAX_ORIGINAL_IMAGE_EMBEDDING_BYTES
        {
            (
                path.to_path_buf(),
                original_mime,
                EmbeddingTransform::Original,
                false,
            )
        } else {
            if preview_path.is_none()
                && !matches!(original_mime.as_str(), "image/jpeg" | "image/png")
            {
                let preview = thumbnail_directory.join(format!("{id}.preview.jpg"));
                let temporary = thumbnail_directory.join(format!("{id}.preview.tmp.jpg"));
                let mut full_preview = image.clone();
                if full_preview.width() > 2560 || full_preview.height() > 2560 {
                    full_preview = full_preview.thumbnail(2560, 2560);
                }
                write_jpeg(&temporary, &full_preview, 90)?;
                replace_file(&temporary, &preview)?;
                preview_path = Some(preview.clone());
            }
            let preserve_png = source_format == "png"
                && (image.color().has_alpha() || image_is_graphic_like(&image));
            let (generated, mime_type) =
                prepare_still_embedding_derivative(&image, thumbnail_directory, id, preserve_png)?;
            (
                generated,
                mime_type,
                EmbeddingTransform::StillImageTranscode,
                true,
            )
        };
    let embedding_duration_seconds = if visual_kind == VisualKind::Animation {
        animation_duration.map(|duration| duration.min(MAX_VIDEO_EMBEDDING_SECONDS))
    } else {
        None
    };
    let embedding_truncated = animation_duration.is_some_and(|duration| {
        visual_kind == VisualKind::Animation && duration > MAX_VIDEO_EMBEDDING_SECONDS
    });
    let embedding_input = MediaEmbeddingInput {
        path: embedding_path.clone(),
        mime_type: embedding_mime_type.clone(),
        representation: "visual",
        source_role: "original",
        modality: if visual_kind == VisualKind::Animation {
            "video"
        } else {
            "image"
        },
        scope: "whole_file",
        ordinal: 0,
        start_ms: None,
        end_ms: None,
        transform: embedding_transform,
        cleanup: cleanup_embedding_path,
    };
    Ok(MediaAnalysis {
        camera: metadata.camera,
        captured_at: metadata
            .captured_at
            .unwrap_or_else(|| fallback_capture_time(path)),
        duration_seconds: animation_duration,
        width: Some(width),
        height: Some(height),
        latitude: metadata.latitude,
        longitude: metadata.longitude,
        thumbnail_path: Some(thumbnail_path),
        preview_path,
        visual_kind,
        frame_count,
        embedding_mime_type,
        embedding_transform,
        embedding_duration_seconds,
        embedding_truncated,
        embedding_inputs: vec![embedding_input],
        title: None,
        artist: None,
        album: None,
        album_artist: None,
        genre: None,
        track_number: None,
        disc_number: None,
        year: None,
        audio_codec: None,
        sample_rate: None,
        channel_count: None,
        bit_rate: None,
    })
}

fn analyze_video(
    path: &Path,
    source_format: &str,
    thumbnail_directory: &Path,
    id: uuid::Uuid,
    ffmpeg_path: &Path,
    cancellation: &CancellationToken,
) -> Result<MediaAnalysis> {
    let mut metadata = track_metadata(path);
    let probe = probe_video(ffmpeg_path, path);
    metadata.duration_seconds = metadata.duration_seconds.or(probe.duration_seconds);
    metadata.width = metadata.width.or(probe.width);
    metadata.height = metadata.height.or(probe.height);
    std::fs::create_dir_all(thumbnail_directory)?;
    let thumbnail_path = thumbnail_directory.join(format!("{id}.jpg"));
    let temporary_thumbnail = thumbnail_directory.join(format!("{id}.video.tmp.jpg"));
    run_ffmpeg(
        ffmpeg_path,
        &[
            "-hide_banner".as_ref(),
            "-loglevel".as_ref(),
            "error".as_ref(),
            "-ss".as_ref(),
            "1".as_ref(),
            "-i".as_ref(),
            path.as_os_str(),
            "-frames:v".as_ref(),
            "1".as_ref(),
            "-vf".as_ref(),
            "scale=512:512:force_original_aspect_ratio=decrease".as_ref(),
            "-q:v".as_ref(),
            "3".as_ref(),
            "-an".as_ref(),
            "-y".as_ref(),
            temporary_thumbnail.as_os_str(),
        ],
        cancellation,
    )?;
    replace_file(&temporary_thumbnail, &thumbnail_path)?;

    let is_native = matches!(source_format, "mp4" | "m4v" | "mov");
    let original_size = std::fs::metadata(path)?.len();
    let duration = metadata.duration_seconds;
    let visual_windows = temporal_windows(
        duration,
        MAX_VIDEO_EMBEDDING_SECONDS,
        VIDEO_EMBEDDING_STRIDE_SECONDS,
    );
    let mut embedding_inputs = Vec::new();
    if is_native
        && visual_windows.len() == 1
        && duration.is_some_and(|value| value <= MAX_VIDEO_EMBEDDING_SECONDS)
        && original_size <= MAX_ORIGINAL_VIDEO_EMBEDDING_BYTES
    {
        embedding_inputs.push(MediaEmbeddingInput {
            path: path.to_path_buf(),
            mime_type: if source_format == "mov" {
                "video/quicktime"
            } else {
                "video/mp4"
            }
            .into(),
            representation: "visual",
            source_role: "original",
            modality: "video",
            scope: "whole_file",
            ordinal: 0,
            start_ms: None,
            end_ms: None,
            transform: EmbeddingTransform::Original,
            cleanup: false,
        });
    } else {
        let whole_file = visual_windows.len() == 1
            && duration.is_some_and(|value| value <= MAX_VIDEO_EMBEDDING_SECONDS);
        for (ordinal, (start, end)) in visual_windows.iter().copied().enumerate() {
            let clip = thumbnail_directory.join(format!("{id}.visual.{ordinal:04}.mp4"));
            let temporary = thumbnail_directory.join(format!("{id}.visual.{ordinal:04}.tmp.mp4"));
            transcode_video_segment(
                ffmpeg_path,
                path,
                &temporary,
                start,
                end - start,
                cancellation,
            )?;
            replace_file(&temporary, &clip)?;
            embedding_inputs.push(MediaEmbeddingInput {
                path: clip,
                mime_type: "video/mp4".into(),
                representation: "visual",
                source_role: "original",
                modality: "video",
                scope: if whole_file { "whole_file" } else { "temporal" },
                ordinal: ordinal as u32,
                start_ms: (!whole_file).then_some((start * 1000.0).round() as u64),
                end_ms: (!whole_file).then_some((end * 1000.0).round() as u64),
                transform: if whole_file {
                    EmbeddingTransform::VideoTranscode
                } else {
                    EmbeddingTransform::VideoClip
                },
                cleanup: true,
            });
        }
    }
    if probe.has_audio {
        let audio_windows = temporal_windows(
            duration,
            MAX_AUDIO_EMBEDDING_SECONDS,
            AUDIO_EMBEDDING_STRIDE_SECONDS,
        );
        let whole_audio = audio_windows.len() == 1
            && duration.is_some_and(|value| value <= MAX_AUDIO_EMBEDDING_SECONDS);
        for (ordinal, (start, end)) in audio_windows.into_iter().enumerate() {
            let clip = thumbnail_directory.join(format!("{id}.audio.{ordinal:04}.m4a"));
            let temporary = thumbnail_directory.join(format!("{id}.audio.{ordinal:04}.tmp.m4a"));
            transcode_audio_segment(
                ffmpeg_path,
                path,
                &temporary,
                start,
                end - start,
                cancellation,
            )?;
            replace_file(&temporary, &clip)?;
            embedding_inputs.push(MediaEmbeddingInput {
                path: clip,
                mime_type: "audio/mp4".into(),
                representation: "audio",
                source_role: "extracted_video_audio",
                modality: "audio",
                scope: if whole_audio {
                    "whole_file"
                } else {
                    "temporal"
                },
                ordinal: ordinal as u32,
                start_ms: (!whole_audio).then_some((start * 1000.0).round() as u64),
                end_ms: (!whole_audio).then_some((end * 1000.0).round() as u64),
                transform: if whole_audio {
                    EmbeddingTransform::AudioTranscode
                } else {
                    EmbeddingTransform::AudioClip
                },
                cleanup: true,
            });
        }
    }
    let primary = embedding_inputs.first().ok_or_else(|| {
        RecallError::UnsupportedMedia("No embeddable video stream was found".into())
    })?;
    let embedding_mime_type = primary.mime_type.clone();
    let embedding_transform = primary.transform;
    let preview_path = None;
    Ok(MediaAnalysis {
        camera: metadata.camera,
        captured_at: metadata
            .captured_at
            .unwrap_or_else(|| fallback_capture_time(path)),
        duration_seconds: metadata.duration_seconds,
        width: metadata.width,
        height: metadata.height,
        latitude: metadata.latitude,
        longitude: metadata.longitude,
        thumbnail_path: Some(thumbnail_path),
        preview_path,
        visual_kind: VisualKind::Video,
        frame_count: probe.frame_count,
        embedding_mime_type,
        embedding_transform,
        embedding_duration_seconds: metadata.duration_seconds,
        embedding_truncated: metadata.duration_seconds.is_none(),
        embedding_inputs,
        title: probe.title,
        artist: probe.artist,
        album: probe.album,
        album_artist: probe.album_artist,
        genre: probe.genre,
        track_number: probe.track_number,
        disc_number: probe.disc_number,
        year: probe.year,
        audio_codec: probe.audio_codec,
        sample_rate: probe.sample_rate,
        channel_count: probe.channel_count,
        bit_rate: probe.bit_rate,
    })
}

fn analyze_audio(
    path: &Path,
    source_format: &str,
    thumbnail_directory: &Path,
    id: uuid::Uuid,
    ffmpeg_path: &Path,
    cancellation: &CancellationToken,
) -> Result<MediaAnalysis> {
    std::fs::create_dir_all(thumbnail_directory)?;
    let probe = probe_video(ffmpeg_path, path);
    let duration = probe.duration_seconds;
    let thumbnail_path = if probe.width.is_some() {
        let thumbnail = thumbnail_directory.join(format!("{id}.jpg"));
        let temporary = thumbnail_directory.join(format!("{id}.audio-art.tmp.jpg"));
        let result = run_ffmpeg(
            ffmpeg_path,
            &[
                "-hide_banner".as_ref(),
                "-loglevel".as_ref(),
                "error".as_ref(),
                "-i".as_ref(),
                path.as_os_str(),
                "-map".as_ref(),
                "0:v:0".as_ref(),
                "-frames:v".as_ref(),
                "1".as_ref(),
                "-vf".as_ref(),
                "scale=512:512:force_original_aspect_ratio=decrease".as_ref(),
                "-y".as_ref(),
                temporary.as_os_str(),
            ],
            cancellation,
        );
        if result.is_ok() {
            replace_file(&temporary, &thumbnail)?;
            Some(thumbnail)
        } else {
            let _ = std::fs::remove_file(temporary);
            None
        }
    } else {
        None
    };
    let original_size = std::fs::metadata(path)?.len();
    let use_original = matches!(source_format, "mp3" | "m4a")
        && original_size <= MAX_ORIGINAL_AUDIO_EMBEDDING_BYTES;
    let windows = temporal_windows(
        duration,
        MAX_AUDIO_EMBEDDING_SECONDS,
        AUDIO_EMBEDDING_STRIDE_SECONDS,
    );
    let mut inputs = Vec::new();
    if use_original
        && windows.len() == 1
        && duration.is_some_and(|value| value <= MAX_AUDIO_EMBEDDING_SECONDS)
    {
        inputs.push(MediaEmbeddingInput {
            path: path.to_path_buf(),
            mime_type: if source_format == "m4a" {
                "audio/mp4"
            } else {
                "audio/mpeg"
            }
            .into(),
            representation: "audio",
            source_role: "original",
            modality: "audio",
            scope: "whole_file",
            ordinal: 0,
            start_ms: None,
            end_ms: None,
            transform: EmbeddingTransform::Original,
            cleanup: false,
        });
    } else {
        let whole_file = windows.len() == 1
            && duration.is_some_and(|value| value <= MAX_AUDIO_EMBEDDING_SECONDS);
        for (ordinal, (start, end)) in windows.into_iter().enumerate() {
            let clip = thumbnail_directory.join(format!("{id}.audio.{ordinal:04}.m4a"));
            let temporary = thumbnail_directory.join(format!("{id}.audio.{ordinal:04}.tmp.m4a"));
            transcode_audio_segment(
                ffmpeg_path,
                path,
                &temporary,
                start,
                end - start,
                cancellation,
            )?;
            replace_file(&temporary, &clip)?;
            inputs.push(MediaEmbeddingInput {
                path: clip,
                mime_type: "audio/mp4".into(),
                representation: "audio",
                source_role: "original",
                modality: "audio",
                scope: if whole_file { "whole_file" } else { "temporal" },
                ordinal: ordinal as u32,
                start_ms: (!whole_file).then_some((start * 1000.0).round() as u64),
                end_ms: (!whole_file).then_some((end * 1000.0).round() as u64),
                transform: if whole_file {
                    EmbeddingTransform::AudioTranscode
                } else {
                    EmbeddingTransform::AudioClip
                },
                cleanup: true,
            });
        }
    }
    let primary = inputs.first().ok_or_else(|| {
        RecallError::UnsupportedMedia("No embeddable audio stream was found".into())
    })?;
    let embedding_mime_type = primary.mime_type.clone();
    let embedding_transform = primary.transform;
    Ok(MediaAnalysis {
        camera: None,
        captured_at: fallback_capture_time(path),
        duration_seconds: duration,
        width: None,
        height: None,
        latitude: None,
        longitude: None,
        thumbnail_path,
        preview_path: None,
        visual_kind: VisualKind::Audio,
        frame_count: None,
        embedding_mime_type,
        embedding_transform,
        embedding_duration_seconds: duration,
        embedding_truncated: duration.is_none(),
        embedding_inputs: inputs,
        title: probe.title,
        artist: probe.artist,
        album: probe.album,
        album_artist: probe.album_artist,
        genre: probe.genre,
        track_number: probe.track_number,
        disc_number: probe.disc_number,
        year: probe.year,
        audio_codec: probe.audio_codec,
        sample_rate: probe.sample_rate,
        channel_count: probe.channel_count,
        bit_rate: probe.bit_rate,
    })
}

fn temporal_windows(duration: Option<f64>, window: f64, stride: f64) -> Vec<(f64, f64)> {
    let Some(duration) = duration.filter(|value| *value > 0.0) else {
        return vec![(0.0, window)];
    };
    if duration <= window {
        return vec![(0.0, duration)];
    }
    let mut result = Vec::new();
    let mut start = 0.0;
    loop {
        let end = (start + window).min(duration);
        result.push((start, end));
        if end >= duration {
            break;
        }
        start += stride;
    }
    result
}

fn transcode_video_segment(
    ffmpeg_path: &Path,
    input: &Path,
    output: &Path,
    start: f64,
    duration: f64,
    cancellation: &CancellationToken,
) -> Result<()> {
    let start = format!("{start:.3}");
    let duration = format!("{duration:.3}");
    run_ffmpeg(
        ffmpeg_path,
        &[
            "-hide_banner".as_ref(),
            "-loglevel".as_ref(),
            "error".as_ref(),
            "-ss".as_ref(),
            std::ffi::OsStr::new(&start),
            "-i".as_ref(),
            input.as_os_str(),
            "-t".as_ref(),
            std::ffi::OsStr::new(&duration),
            "-map".as_ref(),
            "0:v:0".as_ref(),
            "-an".as_ref(),
            "-vf".as_ref(),
            "scale=-2:min(720\\,ih),pad=ceil(iw/2)*2:ceil(ih/2)*2,format=yuv420p".as_ref(),
            "-c:v".as_ref(),
            "mpeg4".as_ref(),
            "-b:v".as_ref(),
            std::ffi::OsStr::new(VIDEO_EMBEDDING_BIT_RATE),
            "-maxrate".as_ref(),
            "1200k".as_ref(),
            "-bufsize".as_ref(),
            "2M".as_ref(),
            "-movflags".as_ref(),
            "+faststart".as_ref(),
            "-y".as_ref(),
            output.as_os_str(),
        ],
        cancellation,
    )
}

fn transcode_audio_segment(
    ffmpeg_path: &Path,
    input: &Path,
    output: &Path,
    start: f64,
    duration: f64,
    cancellation: &CancellationToken,
) -> Result<()> {
    let start = format!("{start:.3}");
    let duration = format!("{duration:.3}");
    run_ffmpeg(
        ffmpeg_path,
        &[
            "-hide_banner".as_ref(),
            "-loglevel".as_ref(),
            "error".as_ref(),
            "-ss".as_ref(),
            std::ffi::OsStr::new(&start),
            "-i".as_ref(),
            input.as_os_str(),
            "-t".as_ref(),
            std::ffi::OsStr::new(&duration),
            "-map".as_ref(),
            "0:a:0".as_ref(),
            "-vn".as_ref(),
            "-c:a".as_ref(),
            "aac".as_ref(),
            "-b:a".as_ref(),
            "128k".as_ref(),
            "-y".as_ref(),
            output.as_os_str(),
        ],
        cancellation,
    )
}

fn decode_image(path: &Path) -> Result<DynamicImage> {
    ImageReader::open(path)
        .map_err(|error| RecallError::Thumbnail(error.to_string()))?
        .with_guessed_format()
        .map_err(|error| RecallError::Thumbnail(error.to_string()))?
        .decode()
        .map_err(|error| RecallError::Thumbnail(error.to_string()))
}

fn write_jpeg(path: &Path, image: &DynamicImage, quality: u8) -> Result<()> {
    let mut output = File::create(path)?;
    JpegEncoder::new_with_quality(&mut output, quality)
        .encode_image(image)
        .map_err(|error| RecallError::Thumbnail(error.to_string()))?;
    output.sync_all()?;
    Ok(())
}

fn write_png(path: &Path, image: &DynamicImage) -> Result<()> {
    image
        .save_with_format(path, image::ImageFormat::Png)
        .map_err(|error| RecallError::Thumbnail(error.to_string()))?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)?
        .sync_all()?;
    Ok(())
}

fn image_is_graphic_like(image: &DynamicImage) -> bool {
    let sample = image.thumbnail(128, 128).to_rgb8();
    let mut colors = std::collections::HashSet::new();
    for pixel in sample.pixels() {
        let [red, green, blue] = pixel.0;
        let key = (u16::from(red >> 4) << 8) | (u16::from(green >> 4) << 4) | u16::from(blue >> 4);
        colors.insert(key);
        if colors.len() > 384 {
            return false;
        }
    }
    true
}

fn prepare_still_embedding_derivative(
    image: &DynamicImage,
    directory: &Path,
    id: uuid::Uuid,
    preserve_png: bool,
) -> Result<(PathBuf, String)> {
    let (path, temporary, mime_type) = if preserve_png {
        (
            directory.join(format!("{id}.embedding.png")),
            directory.join(format!("{id}.embedding.tmp.png")),
            "image/png",
        )
    } else {
        (
            directory.join(format!("{id}.embedding.jpg")),
            directory.join(format!("{id}.embedding.tmp.jpg")),
            "image/jpeg",
        )
    };

    let dimensions = [MAX_STILL_EMBEDDING_DIMENSION, 1_280, 1_024, 768];
    let jpeg_qualities = [STILL_EMBEDDING_JPEG_QUALITY, 78, 82, 80];
    for (index, dimension) in dimensions.into_iter().enumerate() {
        let derivative = image.thumbnail(dimension, dimension);
        if preserve_png {
            write_png(&temporary, &derivative)?;
        } else {
            write_jpeg(&temporary, &derivative, jpeg_qualities[index])?;
        }
        if std::fs::metadata(&temporary)?.len() <= MAX_ORIGINAL_IMAGE_EMBEDDING_BYTES
            || index + 1 == dimensions.len()
        {
            break;
        }
    }
    replace_file(&temporary, &path)?;
    let derivative_size = std::fs::metadata(&path)?.len();
    tracing::info!(
        derivative_size_bytes = derivative_size,
        derivative_mime_type = mime_type,
        max_dimension = MAX_STILL_EMBEDDING_DIMENSION,
        "still-image embedding derivative prepared"
    );
    Ok((path, mime_type.to_string()))
}

fn animation_metrics(
    path: &Path,
    source_format: &str,
    ffmpeg_path: Option<&Path>,
) -> Result<(VisualKind, Option<u32>, Option<f64>)> {
    let (frame_count, duration) = match source_format {
        "gif" => {
            let decoder = GifDecoder::new(BufReader::new(File::open(path)?))
                .map_err(|error| RecallError::UnsupportedMedia(error.to_string()))?;
            frame_metrics(decoder.into_frames())?
        }
        "png" | "apng" => {
            let decoder = PngDecoder::new(BufReader::new(File::open(path)?))
                .map_err(|error| RecallError::UnsupportedMedia(error.to_string()))?;
            if decoder
                .is_apng()
                .map_err(|error| RecallError::UnsupportedMedia(error.to_string()))?
            {
                frame_metrics(
                    decoder
                        .apng()
                        .map_err(|error| RecallError::UnsupportedMedia(error.to_string()))?
                        .into_frames(),
                )?
            } else {
                (1, 0.0)
            }
        }
        "webp" => {
            let decoder = WebPDecoder::new(BufReader::new(File::open(path)?))
                .map_err(|error| RecallError::UnsupportedMedia(error.to_string()))?;
            if decoder.has_animation() {
                frame_metrics(decoder.into_frames())?
            } else {
                (1, 0.0)
            }
        }
        "avif" | "heic" | "heif" => {
            let probe = ffmpeg_path.map(|ffmpeg| probe_video(ffmpeg, path));
            (
                probe
                    .as_ref()
                    .and_then(|value| value.frame_count)
                    .unwrap_or(1),
                probe
                    .and_then(|value| value.duration_seconds)
                    .unwrap_or(0.0),
            )
        }
        _ => (1, 0.0),
    };
    Ok(if frame_count > 1 {
        (
            VisualKind::Animation,
            Some(frame_count),
            Some(duration.max(0.0)),
        )
    } else {
        (VisualKind::Still, Some(1), None)
    })
}

fn frame_metrics<'a>(frames: image::Frames<'a>) -> Result<(u32, f64)> {
    let mut count = 0_u32;
    let mut duration_ms = 0_f64;
    for frame in frames.take(MAX_ANIMATION_FRAMES_TO_INSPECT + 1) {
        let frame = frame.map_err(|error| RecallError::UnsupportedMedia(error.to_string()))?;
        count = count.saturating_add(1);
        let (numerator, denominator) = frame.delay().numer_denom_ms();
        if denominator > 0 {
            duration_ms += f64::from(numerator) / f64::from(denominator);
        }
    }
    if usize::try_from(count).unwrap_or(usize::MAX) > MAX_ANIMATION_FRAMES_TO_INSPECT {
        return Err(RecallError::UnsupportedMedia(format!(
            "animated image exceeds the {MAX_ANIMATION_FRAMES_TO_INSPECT}-frame safety limit"
        )));
    }
    Ok((count.max(1), duration_ms / 1_000.0))
}

fn render_still_with_ffmpeg(
    ffmpeg_path: &Path,
    input: &Path,
    output: &Path,
    cancellation: &CancellationToken,
) -> Result<()> {
    run_ffmpeg(
        ffmpeg_path,
        &[
            "-hide_banner".as_ref(),
            "-loglevel".as_ref(),
            "error".as_ref(),
            "-i".as_ref(),
            input.as_os_str(),
            "-frames:v".as_ref(),
            "1".as_ref(),
            "-vf".as_ref(),
            "scale=2560:2560:force_original_aspect_ratio=decrease".as_ref(),
            "-q:v".as_ref(),
            "2".as_ref(),
            "-y".as_ref(),
            output.as_os_str(),
        ],
        cancellation,
    )
}

fn transcode_to_mp4(
    ffmpeg_path: &Path,
    input: &Path,
    output: &Path,
    max_seconds: Option<f64>,
    cancellation: &CancellationToken,
) -> Result<()> {
    let mut arguments = vec![
        "-hide_banner".as_ref(),
        "-loglevel".as_ref(),
        "error".as_ref(),
        "-i".as_ref(),
        input.as_os_str(),
    ];
    let duration;
    if let Some(max_seconds) = max_seconds {
        duration = format!("{max_seconds:.3}");
        arguments.extend(["-t".as_ref(), std::ffi::OsStr::new(&duration)]);
    }
    arguments.extend([
        "-map".as_ref(),
        "0:v:0".as_ref(),
        "-an".as_ref(),
        "-vf".as_ref(),
        "scale=-2:min(720\\,ih),pad=ceil(iw/2)*2:ceil(ih/2)*2,format=yuv420p".as_ref(),
        "-c:v".as_ref(),
        "mpeg4".as_ref(),
        "-b:v".as_ref(),
        std::ffi::OsStr::new(VIDEO_EMBEDDING_BIT_RATE),
        "-maxrate".as_ref(),
        "1200k".as_ref(),
        "-bufsize".as_ref(),
        "2M".as_ref(),
        "-movflags".as_ref(),
        "+faststart".as_ref(),
        "-y".as_ref(),
        output.as_os_str(),
    ]);
    run_ffmpeg(ffmpeg_path, &arguments, cancellation)
}

#[derive(Default)]
struct VideoProbe {
    duration_seconds: Option<f64>,
    width: Option<u32>,
    height: Option<u32>,
    frame_count: Option<u32>,
    has_audio: bool,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    album_artist: Option<String>,
    genre: Option<String>,
    track_number: Option<u32>,
    disc_number: Option<u32>,
    year: Option<i32>,
    audio_codec: Option<String>,
    sample_rate: Option<u32>,
    channel_count: Option<u32>,
    bit_rate: Option<u64>,
}

fn probe_video(ffmpeg_path: &Path, path: &Path) -> VideoProbe {
    let executable = ffmpeg_path.with_file_name(if cfg!(target_os = "windows") {
        "ffprobe.exe"
    } else {
        "ffprobe"
    });
    if !executable.is_file() {
        return VideoProbe::default();
    }
    let output = match Command::new(executable)
        .args([
            "-v",
            "error",
            "-count_frames",
            "-show_entries",
            "stream=codec_type,codec_name,width,height,nb_frames,nb_read_frames,duration,sample_rate,channels,bit_rate:format=duration,bit_rate:format_tags=title,artist,album,album_artist,genre,track,disc,date,year",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
    {
        Ok(output) if output.status.success() => output,
        _ => return VideoProbe::default(),
    };
    let value: serde_json::Value = match serde_json::from_slice(&output.stdout) {
        Ok(value) => value,
        Err(_) => return VideoProbe::default(),
    };
    let streams = value
        .get("streams")
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    let stream = streams
        .iter()
        .find(|value| value.get("codec_type").and_then(|v| v.as_str()) == Some("video"));
    let audio = streams
        .iter()
        .find(|value| value.get("codec_type").and_then(|v| v.as_str()) == Some("audio"));
    let parse_number = |value: Option<&serde_json::Value>| {
        value
            .and_then(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| Some(value.to_string()))
            })
            .and_then(|value| value.parse::<f64>().ok())
    };
    let format = value.get("format");
    let tags = format.and_then(|value| value.get("tags"));
    let tag = |name: &str| {
        tags.and_then(|value| value.get(name))
            .and_then(|value| value.as_str())
            .map(str::to_owned)
    };
    let leading_number =
        |value: Option<String>| value.and_then(|value| value.split('/').next()?.parse().ok());
    VideoProbe {
        duration_seconds: parse_number(stream.and_then(|value| value.get("duration")))
            .or_else(|| parse_number(format.and_then(|value| value.get("duration")))),
        width: stream
            .and_then(|value| value.get("width"))
            .and_then(|value| value.as_u64())
            .and_then(|value| u32::try_from(value).ok()),
        height: stream
            .and_then(|value| value.get("height"))
            .and_then(|value| value.as_u64())
            .and_then(|value| u32::try_from(value).ok()),
        frame_count: parse_number(stream.and_then(|value| {
            value
                .get("nb_read_frames")
                .or_else(|| value.get("nb_frames"))
        }))
        .and_then(|value| u32::try_from(value as u64).ok()),
        has_audio: audio.is_some(),
        title: tag("title"),
        artist: tag("artist"),
        album: tag("album"),
        album_artist: tag("album_artist"),
        genre: tag("genre"),
        track_number: leading_number(tag("track")),
        disc_number: leading_number(tag("disc")),
        year: tag("year")
            .or_else(|| tag("date"))
            .and_then(|value| value.get(..4)?.parse().ok()),
        audio_codec: audio
            .and_then(|value| value.get("codec_name"))
            .and_then(|value| value.as_str())
            .map(str::to_owned),
        sample_rate: parse_number(audio.and_then(|value| value.get("sample_rate")))
            .map(|value| value as u32),
        channel_count: audio
            .and_then(|value| value.get("channels"))
            .and_then(|value| value.as_u64())
            .map(|value| value as u32),
        bit_rate: parse_number(audio.and_then(|value| value.get("bit_rate")))
            .or_else(|| parse_number(format.and_then(|value| value.get("bit_rate"))))
            .map(|value| value as u64),
    }
}

pub fn resolve_ffmpeg(resource_directory: Option<&Path>) -> Option<PathBuf> {
    let executable_name = if cfg!(target_os = "windows") {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    let mut candidates = Vec::new();
    if let Some(configured) = std::env::var_os("RECALL_FFMPEG_PATH") {
        let configured = PathBuf::from(configured);
        if configured.components().count() == 1 {
            candidates.extend(path_executable_candidates(
                configured.as_os_str(),
                std::env::var_os("PATH").as_deref(),
            ));
        } else {
            candidates.push(configured);
        }
    }
    if let Some(directory) = resource_directory {
        candidates.push(directory.join(executable_name));
        candidates.push(directory.join("binaries").join(executable_name));
    }
    if let Ok(executable) = std::env::current_exe() {
        if let Some(directory) = executable.parent() {
            candidates.push(directory.join(executable_name));
        }
    }
    candidates.extend(path_executable_candidates(
        std::ffi::OsStr::new(executable_name),
        std::env::var_os("PATH").as_deref(),
    ));

    for candidate in candidates {
        if executable_works(&candidate, "-version") {
            let resolved = candidate.canonicalize().unwrap_or(candidate);
            tracing::info!(path = %resolved.display(), "using FFmpeg");
            return Some(resolved);
        }
    }
    None
}

pub fn ffprobe_is_available(ffmpeg_path: &Path) -> bool {
    let executable = ffmpeg_path.with_file_name(if cfg!(target_os = "windows") {
        "ffprobe.exe"
    } else {
        "ffprobe"
    });
    executable_works(&executable, "-version")
}

pub fn media_runtime_info(
    ffmpeg_path: Option<&Path>,
    resource_directory: Option<&Path>,
) -> MediaRuntimeInfo {
    let Some(ffmpeg_path) = ffmpeg_path else {
        return MediaRuntimeInfo {
            available: false,
            version: None,
            license: None,
            origin: None,
            failed_component: Some("FFmpeg".into()),
            reinstall_required: cfg!(target_os = "windows") && resource_directory.is_some(),
        };
    };
    let output = Command::new(ffmpeg_path)
        .arg("-version")
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success());
    let description = output
        .as_ref()
        .map(|output| String::from_utf8_lossy(&output.stdout));
    let version = description.as_deref().and_then(ffmpeg_version);
    let ffprobe = ffmpeg_path.with_file_name(if cfg!(target_os = "windows") {
        "ffprobe.exe"
    } else {
        "ffprobe"
    });
    let probe_output = Command::new(&ffprobe)
        .arg("-version")
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success());
    let probe_version = probe_output
        .as_ref()
        .map(|output| String::from_utf8_lossy(&output.stdout))
        .as_deref()
        .and_then(tool_version);
    let mut failed_component = if output.is_none() {
        Some("FFmpeg".into())
    } else if probe_output.is_none() {
        Some("FFprobe".into())
    } else if version != probe_version {
        Some("FFmpeg/FFprobe version mismatch".into())
    } else {
        None
    };
    if failed_component.is_none() && ffmpeg_origin(ffmpeg_path, resource_directory) == "bundled" {
        failed_component = verify_packaged_runtime(
            ffmpeg_path,
            &ffprobe,
            version.as_deref(),
            resource_directory,
        )
        .err();
    }
    MediaRuntimeInfo {
        available: failed_component.is_none(),
        version,
        license: description.as_deref().and_then(ffmpeg_license),
        origin: Some(ffmpeg_origin(ffmpeg_path, resource_directory)),
        reinstall_required: failed_component.is_some()
            && cfg!(target_os = "windows")
            && resource_directory.is_some(),
        failed_component,
    }
}

#[derive(Deserialize)]
struct PackagedRuntimeManifest {
    version: String,
    files: std::collections::HashMap<String, String>,
}

fn verify_packaged_runtime(
    ffmpeg: &Path,
    ffprobe: &Path,
    version: Option<&str>,
    resource_directory: Option<&Path>,
) -> std::result::Result<(), String> {
    let manifest_path = resource_directory
        .ok_or_else(|| "FFmpeg runtime manifest".to_string())?
        .join("licenses")
        .join("FFMPEG-PROVENANCE.json");
    let manifest: PackagedRuntimeManifest = serde_json::from_slice(
        &std::fs::read(&manifest_path).map_err(|_| "FFmpeg runtime manifest".to_string())?,
    )
    .map_err(|_| "FFmpeg runtime manifest".to_string())?;
    if version != Some(manifest.version.as_str()) {
        return Err("FFmpeg runtime manifest version".into());
    }
    for (name, path) in [("ffmpeg.exe", ffmpeg), ("ffprobe.exe", ffprobe)] {
        let expected = manifest
            .files
            .get(name)
            .ok_or_else(|| format!("{name} manifest hash"))?;
        let bytes = std::fs::read(path).map_err(|_| name.to_string())?;
        let actual = format!("{:x}", Sha256::digest(bytes));
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(format!("{name} checksum"));
        }
    }
    Ok(())
}

fn ffmpeg_version(description: &str) -> Option<String> {
    tool_version(description)
}

fn tool_version(description: &str) -> Option<String> {
    description
        .lines()
        .next()?
        .split_once(" version ")?
        .1
        .split_whitespace()
        .next()
        .map(str::to_string)
}

fn ffmpeg_license(description: &str) -> Option<String> {
    let configuration = description
        .lines()
        .find_map(|line| line.trim().strip_prefix("configuration:"))?;
    Some(
        if configuration.contains("--enable-nonfree") {
            "nonfree / not redistributable"
        } else if configuration.contains("--enable-gpl")
            && configuration.contains("--enable-version3")
        {
            "GPLv3+"
        } else if configuration.contains("--enable-gpl") {
            "GPLv2+"
        } else if configuration.contains("--enable-version3") {
            "LGPLv3+"
        } else {
            "LGPLv2.1+"
        }
        .to_string(),
    )
}

fn ffmpeg_origin(ffmpeg_path: &Path, resource_directory: Option<&Path>) -> &'static str {
    if let Some(configured) = std::env::var_os("RECALL_FFMPEG_PATH") {
        let configured = PathBuf::from(configured);
        if configured.components().count() > 1
            && configured.canonicalize().ok() == ffmpeg_path.canonicalize().ok()
        {
            return "override";
        }
    }
    if resource_directory.is_some_and(|directory| {
        ffmpeg_path
            .canonicalize()
            .ok()
            .zip(directory.canonicalize().ok())
            .is_some_and(|(path, directory)| path.starts_with(directory))
    }) {
        "bundled"
    } else {
        "system"
    }
}

fn path_executable_candidates(
    executable: &std::ffi::OsStr,
    path: Option<&std::ffi::OsStr>,
) -> Vec<PathBuf> {
    path.map(std::env::split_paths)
        .into_iter()
        .flatten()
        .map(|directory| directory.join(executable))
        .collect()
}

fn executable_works(executable: &Path, check_argument: &str) -> bool {
    executable.is_file()
        && Command::new(executable)
            .arg(check_argument)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
}

fn run_ffmpeg(
    executable: &Path,
    arguments: &[&std::ffi::OsStr],
    cancellation: &CancellationToken,
) -> Result<()> {
    let started = std::time::Instant::now();
    tracing::debug!(
        argument_count = arguments.len(),
        "FFmpeg media processing started"
    );
    let mut child = Command::new(executable)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| RecallError::Thumbnail(format!("could not start FFmpeg: {error}")))?;
    let stderr = child.stderr.take();
    let stderr_reader = thread::spawn(move || {
        let mut summary = String::new();
        if let Some(stderr) = stderr {
            let _ = stderr.take(16 * 1024).read_to_string(&mut summary);
        }
        summary
    });
    let status = loop {
        if cancellation.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stderr_reader.join();
            tracing::info!(
                elapsed_ms = started.elapsed().as_millis(),
                "FFmpeg media processing canceled"
            );
            return Err(RecallError::OperationCanceled);
        }
        if started.elapsed() > Duration::from_secs(180) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stderr_reader.join();
            tracing::warn!(
                elapsed_ms = started.elapsed().as_millis(),
                "FFmpeg media processing timed out"
            );
            return Err(RecallError::Thumbnail(
                "FFmpeg media processing timed out".into(),
            ));
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        thread::sleep(Duration::from_millis(50));
    };
    let summary = stderr_reader.join().unwrap_or_default();
    if !status.success() {
        tracing::warn!(
            status = ?status.code(),
            elapsed_ms = started.elapsed().as_millis(),
            stderr_bytes = summary.len(),
            "FFmpeg media processing failed"
        );
        return Err(RecallError::Thumbnail(
            "FFmpeg could not process this media file".into(),
        ));
    }
    tracing::debug!(
        elapsed_ms = started.elapsed().as_millis(),
        "FFmpeg media processing completed"
    );
    Ok(())
}

fn replace_file(source: &Path, destination: &Path) -> Result<()> {
    if destination.exists() {
        std::fs::remove_file(destination)?;
    }
    std::fs::rename(source, destination)?;
    Ok(())
}

#[derive(Default)]
struct ExtractedMetadata {
    camera: Option<String>,
    captured_at: Option<DateTime<FixedOffset>>,
    duration_seconds: Option<f64>,
    width: Option<u32>,
    height: Option<u32>,
    latitude: Option<f64>,
    longitude: Option<f64>,
    orientation: Option<u8>,
}

fn image_metadata(path: &Path) -> ExtractedMetadata {
    let exif = match nom_exif::read_exif(path) {
        Ok(exif) => exif,
        Err(nom_exif::Error::ExifNotFound | nom_exif::Error::UnsupportedFormat) => {
            return ExtractedMetadata::default();
        }
        Err(error) => {
            tracing::warn!(
                extension = ?path.extension().and_then(|value| value.to_str()),
                error = %error,
                "could not parse image metadata"
            );
            return ExtractedMetadata::default();
        }
    };
    let gps = exif.gps_info();
    ExtractedMetadata {
        camera: combine_camera(
            exif.get(ExifTag::Make).and_then(|value| value.as_str()),
            exif.get(ExifTag::Model).and_then(|value| value.as_str()),
        ),
        captured_at: [
            ExifTag::DateTimeOriginal,
            ExifTag::CreateDate,
            ExifTag::ModifyDate,
        ]
        .into_iter()
        .find_map(|tag| exif.get(tag).and_then(|value| value.as_datetime()))
        .map(|value| value.or_offset(utc_offset())),
        width: exif
            .get(ExifTag::ExifImageWidth)
            .or_else(|| exif.get(ExifTag::ImageWidth))
            .and_then(entry_u32),
        height: exif
            .get(ExifTag::ExifImageHeight)
            .or_else(|| exif.get(ExifTag::ImageHeight))
            .and_then(entry_u32),
        latitude: gps.and_then(|value| value.latitude_decimal()),
        longitude: gps.and_then(|value| value.longitude_decimal()),
        orientation: exif
            .get(ExifTag::Orientation)
            .and_then(|value| value.as_u16())
            .and_then(|value| u8::try_from(value).ok()),
        ..ExtractedMetadata::default()
    }
}

fn track_metadata(path: &Path) -> ExtractedMetadata {
    let track = match nom_exif::read_track(path) {
        Ok(track) => track,
        Err(error) => {
            tracing::warn!(
                extension = ?path.extension().and_then(|value| value.to_str()),
                error = %error,
                "could not parse video metadata"
            );
            return ExtractedMetadata::default();
        }
    };
    let gps = track.gps_info();
    ExtractedMetadata {
        camera: combine_camera(
            track
                .get(TrackInfoTag::Make)
                .and_then(|value| value.as_str()),
            track
                .get(TrackInfoTag::Model)
                .and_then(|value| value.as_str()),
        ),
        captured_at: track
            .get(TrackInfoTag::CreateDate)
            .and_then(|value| value.as_datetime())
            .map(|value| value.or_offset(utc_offset())),
        duration_seconds: track
            .get(TrackInfoTag::DurationMs)
            .and_then(|value| value.as_u64())
            .map(|milliseconds| milliseconds as f64 / 1_000.0),
        width: track.get(TrackInfoTag::Width).and_then(entry_u32),
        height: track.get(TrackInfoTag::Height).and_then(entry_u32),
        latitude: gps.and_then(|value| value.latitude_decimal()),
        longitude: gps.and_then(|value| value.longitude_decimal()),
        ..ExtractedMetadata::default()
    }
}

fn entry_u32(value: &nom_exif::EntryValue) -> Option<u32> {
    value
        .as_u32()
        .or_else(|| value.as_u16().map(u32::from))
        .or_else(|| value.as_u64().and_then(|number| u32::try_from(number).ok()))
}

fn combine_camera(make: Option<&str>, model: Option<&str>) -> Option<String> {
    let make = make.map(str::trim).filter(|value| !value.is_empty());
    let model = model.map(str::trim).filter(|value| !value.is_empty());
    match (make, model) {
        (Some(make), Some(model)) if model.to_lowercase().starts_with(&make.to_lowercase()) => {
            Some(model.to_string())
        }
        (Some(make), Some(model)) => Some(format!("{make} {model}")),
        (Some(value), None) | (None, Some(value)) => Some(value.to_string()),
        (None, None) => None,
    }
}

fn fallback_capture_time(path: &Path) -> DateTime<FixedOffset> {
    filename_capture_time(path)
        .or_else(|| {
            path.metadata()
                .ok()
                .and_then(|metadata| metadata.modified().ok())
                .map(DateTime::<Utc>::from)
                .map(|value| value.fixed_offset())
        })
        .unwrap_or_else(|| DateTime::<Utc>::from(SystemTime::UNIX_EPOCH).fixed_offset())
}

fn filename_capture_time(path: &Path) -> Option<DateTime<FixedOffset>> {
    let stem = path.file_stem()?.to_str()?;
    let groups = stem
        .split(|character: char| !character.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    for (index, group) in groups.iter().enumerate() {
        if group.len() == 8 {
            let date = NaiveDate::parse_from_str(group, "%Y%m%d").ok()?;
            let time = groups
                .get(index + 1)
                .filter(|value| value.len() >= 6)
                .and_then(|value| NaiveTime::parse_from_str(&value[..6], "%H%M%S").ok())
                .unwrap_or_default();
            return NaiveDateTime::new(date, time)
                .and_local_timezone(utc_offset())
                .single();
        }
    }
    None
}

fn utc_offset() -> FixedOffset {
    FixedOffset::east_opt(0).expect("UTC offset is valid")
}

fn classify(
    root: &Path,
    path: &Path,
    known: &std::collections::HashMap<PathBuf, KnownFile>,
) -> Option<Result<DiscoveredMedia>> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let (media_type, mime_type, source_format) = format_spec(&extension)?;
    Some((|| {
        let metadata = path.metadata()?;
        let relative_path = path
            .strip_prefix(root)
            .map_err(|error| RecallError::Internal(error.to_string()))?
            .to_path_buf();
        let modified_at = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let modified_at = DateTime::<Utc>::from(modified_at);
        let unchanged = known.get(&relative_path).filter(|known| {
            known.file_size == metadata.len() && known.modified_at == modified_at.to_rfc3339()
        });
        let fingerprint_unchanged = unchanged.is_some();
        let content_hash = match unchanged {
            Some(known) => known.content_hash.clone(),
            None => hash_file(path)?,
        };
        let after_hash = path.metadata()?;
        if after_hash.len() != metadata.len()
            || DateTime::<Utc>::from(after_hash.modified().unwrap_or(SystemTime::UNIX_EPOCH))
                != modified_at
        {
            return Err(RecallError::Filesystem(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "file changed while Recall was reading it",
            )));
        }
        Ok(DiscoveredMedia {
            relative_path,
            filename: path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("media")
                .to_string(),
            mime_type: mime_type.to_string(),
            media_type,
            source_format: source_format.to_string(),
            file_size: metadata.len(),
            modified_at,
            content_hash,
            fingerprint_unchanged,
        })
    })())
}

fn format_spec(extension: &str) -> Option<(MediaType, &'static str, &'static str)> {
    Some(match extension {
        "jpg" | "jpeg" | "jfif" | "pjpeg" | "pjp" => (MediaType::Image, "image/jpeg", "jpeg"),
        "png" => (MediaType::Image, "image/png", "png"),
        "apng" => (MediaType::Image, "image/apng", "apng"),
        "webp" => (MediaType::Image, "image/webp", "webp"),
        "gif" => (MediaType::Image, "image/gif", "gif"),
        "heic" => (MediaType::Image, "image/heic", "heic"),
        "heif" | "hif" => (MediaType::Image, "image/heif", "heif"),
        "avif" => (MediaType::Image, "image/avif", "avif"),
        "bmp" | "dib" => (MediaType::Image, "image/bmp", "bmp"),
        "tif" | "tiff" => (MediaType::Image, "image/tiff", "tiff"),
        "ico" => (MediaType::Image, "image/x-icon", "ico"),
        "mp4" => (MediaType::Video, "video/mp4", "mp4"),
        "m4v" => (MediaType::Video, "video/x-m4v", "m4v"),
        "mov" => (MediaType::Video, "video/quicktime", "mov"),
        "avi" => (MediaType::Video, "video/x-msvideo", "avi"),
        "mkv" => (MediaType::Video, "video/x-matroska", "mkv"),
        "webm" => (MediaType::Video, "video/webm", "webm"),
        "wmv" => (MediaType::Video, "video/x-ms-wmv", "wmv"),
        "flv" => (MediaType::Video, "video/x-flv", "flv"),
        "3gp" => (MediaType::Video, "video/3gpp", "3gp"),
        "3g2" => (MediaType::Video, "video/3gpp2", "3g2"),
        "mpeg" | "mpg" | "mpe" => (MediaType::Video, "video/mpeg", "mpeg"),
        "mts" | "m2ts" => (MediaType::Video, "video/mp2t", "mpeg-ts"),
        "mp3" => (MediaType::Audio, "audio/mpeg", "mp3"),
        "wav" | "wave" => (MediaType::Audio, "audio/wav", "wav"),
        "flac" => (MediaType::Audio, "audio/flac", "flac"),
        "m4a" => (MediaType::Audio, "audio/mp4", "m4a"),
        "aac" => (MediaType::Audio, "audio/aac", "aac"),
        "ogg" | "oga" => (MediaType::Audio, "audio/ogg", "ogg"),
        "opus" => (MediaType::Audio, "audio/opus", "opus"),
        "aif" | "aiff" => (MediaType::Audio, "audio/aiff", "aiff"),
        "alac" => (MediaType::Audio, "audio/x-alac", "alac"),
        "wma" => (MediaType::Audio, "audio/x-ms-wma", "wma"),
        "amr" => (MediaType::Audio, "audio/amr", "amr"),
        _ => return None,
    })
}

fn hash_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{codecs::gif::GifEncoder, Delay, Frame, RgbaImage};

    #[test]
    fn supported_extensions_are_case_insensitive() {
        let root = Path::new("C:/library");
        let known = std::collections::HashMap::new();
        assert!(classify(root, Path::new("C:/library/PHOTO.JPG"), &known).is_some());
        assert!(classify(root, Path::new("C:/library/portrait.HEIC"), &known).is_some());
        assert!(classify(root, Path::new("C:/library/animation.GIF"), &known).is_some());
        assert!(classify(root, Path::new("C:/library/archive.MKV"), &known).is_some());
        assert!(classify(root, Path::new("C:/library/podcast.FLAC"), &known).is_some());
        assert!(classify(root, Path::new("C:/library/song.M4A"), &known).is_some());
        assert!(classify(root, Path::new("C:/library/notes.txt"), &known).is_none());
    }

    #[test]
    fn classification_marks_only_matching_filesystem_fingerprints_unchanged() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("photo.jpg");
        std::fs::write(&path, b"not actually a jpeg").unwrap();
        let metadata = path.metadata().unwrap();
        let relative_path = PathBuf::from("photo.jpg");
        let known = std::collections::HashMap::from([(
            relative_path.clone(),
            KnownFile {
                file_size: metadata.len(),
                modified_at: DateTime::<Utc>::from(metadata.modified().unwrap()).to_rfc3339(),
                content_hash: "cached-hash".into(),
            },
        )]);

        let unchanged = classify(directory.path(), &path, &known).unwrap().unwrap();
        assert!(unchanged.fingerprint_unchanged);
        assert_eq!(unchanged.content_hash, "cached-hash");

        let stale = std::collections::HashMap::from([(
            relative_path,
            KnownFile {
                file_size: metadata.len(),
                modified_at: DateTime::<Utc>::UNIX_EPOCH.to_rfc3339(),
                content_hash: "stale-hash".into(),
            },
        )]);
        let changed = classify(directory.path(), &path, &stale).unwrap().unwrap();
        assert!(!changed.fingerprint_unchanged);
        assert_ne!(changed.content_hash, "stale-hash");
    }

    #[test]
    fn temporal_chunk_plans_cover_long_video_and_audio_with_overlap() {
        assert_eq!(
            temporal_windows(
                Some(301.0),
                MAX_VIDEO_EMBEDDING_SECONDS,
                VIDEO_EMBEDDING_STRIDE_SECONDS
            ),
            vec![(0.0, 120.0), (115.0, 235.0), (230.0, 301.0)]
        );
        assert_eq!(
            temporal_windows(
                Some(360.0),
                MAX_AUDIO_EMBEDDING_SECONDS,
                AUDIO_EMBEDDING_STRIDE_SECONDS
            ),
            vec![(0.0, 180.0), (175.0, 355.0), (350.0, 360.0)]
        );
    }

    #[test]
    fn audio_formats_are_first_class_media() {
        for extension in [
            "mp3", "wav", "flac", "m4a", "aac", "ogg", "opus", "aiff", "alac", "wma", "amr",
        ] {
            assert_eq!(
                format_spec(extension).unwrap().0,
                MediaType::Audio,
                "{extension}"
            );
        }
    }

    #[test]
    fn path_lookup_builds_platform_native_ffmpeg_candidates() {
        let first = PathBuf::from("tools-a");
        let second = PathBuf::from("tools-b");
        let path = std::env::join_paths([&first, &second]).unwrap();
        let executable = std::ffi::OsStr::new(if cfg!(target_os = "windows") {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        });
        assert_eq!(
            path_executable_candidates(executable, Some(&path)),
            vec![first.join(executable), second.join(executable)]
        );
    }

    #[test]
    fn ffmpeg_build_metadata_reports_version_and_license_mode() {
        let lgpl =
            "ffmpeg version 8.1.2 Copyright\nconfiguration: --enable-static --disable-debug\n";
        assert_eq!(ffmpeg_version(lgpl).as_deref(), Some("8.1.2"));
        assert_eq!(ffmpeg_license(lgpl).as_deref(), Some("LGPLv2.1+"));

        let gpl = "ffmpeg version N-123\nconfiguration: --enable-gpl --enable-version3 --enable-libx264\n";
        assert_eq!(ffmpeg_license(gpl).as_deref(), Some("GPLv3+"));

        let nonfree = "ffmpeg version N-124\nconfiguration: --enable-nonfree\n";
        assert_eq!(
            ffmpeg_license(nonfree).as_deref(),
            Some("nonfree / not redistributable")
        );
    }

    #[test]
    fn static_and_animated_gifs_are_distinct_source_images() {
        let directory = tempfile::tempdir().unwrap();
        let static_path = directory.path().join("static.gif");
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(8, 8, image::Rgba([1, 2, 3, 255])))
            .save(&static_path)
            .unwrap();
        assert_eq!(
            animation_metrics(&static_path, "gif", None).unwrap(),
            (VisualKind::Still, Some(1), None)
        );

        let animated_path = directory.path().join("animated.gif");
        let output = File::create(&animated_path).unwrap();
        let mut encoder = GifEncoder::new(output);
        encoder
            .encode_frames((0..2).map(|value| {
                Frame::from_parts(
                    RgbaImage::from_pixel(8, 8, image::Rgba([value, 0, 0, 255])),
                    0,
                    0,
                    Delay::from_numer_denom_ms(100, 1),
                )
            }))
            .unwrap();
        drop(encoder);
        let (kind, frames, duration) = animation_metrics(&animated_path, "gif", None).unwrap();
        assert_eq!(kind, VisualKind::Animation);
        assert_eq!(frames, Some(2));
        assert_eq!(duration, Some(0.2));
        assert_eq!(format_spec("gif").unwrap().0, MediaType::Image);
    }

    #[test]
    fn camera_and_filename_date_are_normalized() {
        assert_eq!(
            combine_camera(Some("Apple"), Some("Apple iPhone 15 Pro")),
            Some("Apple iPhone 15 Pro".into())
        );
        assert_eq!(
            combine_camera(Some("FUJIFILM"), Some("X-T5")),
            Some("FUJIFILM X-T5".into())
        );
        let captured = filename_capture_time(Path::new("IMG_20250716_123045.jpg")).unwrap();
        assert_eq!(
            captured.format("%Y-%m-%d %H:%M:%S").to_string(),
            "2025-07-16 12:30:45"
        );
    }

    #[test]
    fn image_analysis_generates_bounded_thumbnail() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("fixture.png");
        image::RgbImage::new(900, 450).save(&input).unwrap();
        let analysis = analyze_image(
            &input,
            "png",
            &directory.path().join("thumbs"),
            uuid::Uuid::nil(),
            None,
            &CancellationToken::new(),
        )
        .expect("analyzed image");
        let thumbnail = image::open(analysis.thumbnail_path.unwrap()).unwrap();
        assert_eq!(thumbnail.dimensions(), (512, 256));
        assert_eq!((analysis.width, analysis.height), (Some(900), Some(450)));
        assert_eq!(analysis.visual_kind, VisualKind::Still);
        assert_eq!(analysis.frame_count, Some(1));
        assert_eq!(analysis.embedding_transform, EmbeddingTransform::Original);
        assert!(!analysis.embedding_inputs[0].cleanup);
    }

    #[test]
    fn oversized_still_uses_a_bounded_temporary_embedding_derivative() {
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("oversized.jpg");
        let image = DynamicImage::ImageRgb8(image::RgbImage::from_fn(2_400, 1_600, |x, y| {
            image::Rgb([(x % 251) as u8, (y % 241) as u8, ((x + y) % 239) as u8])
        }));
        write_jpeg(&input, &image, 96).unwrap();
        if std::fs::metadata(&input).unwrap().len() <= MAX_ORIGINAL_IMAGE_EMBEDDING_BYTES {
            std::fs::OpenOptions::new()
                .write(true)
                .open(&input)
                .unwrap()
                .set_len(MAX_ORIGINAL_IMAGE_EMBEDDING_BYTES + 1)
                .unwrap();
        }

        let analysis = analyze_image(
            &input,
            "jpg",
            &directory.path().join("thumbs"),
            uuid::Uuid::nil(),
            None,
            &CancellationToken::new(),
        )
        .expect("analyzed oversized image");
        let derivative = &analysis.embedding_inputs[0];
        assert_eq!(
            analysis.embedding_transform,
            EmbeddingTransform::StillImageTranscode
        );
        assert_eq!(derivative.mime_type, "image/jpeg");
        assert_ne!(derivative.path, input);
        assert!(derivative.cleanup);
        assert!(
            std::fs::metadata(&derivative.path).unwrap().len()
                <= MAX_ORIGINAL_IMAGE_EMBEDDING_BYTES
        );
        let prepared = image::open(&derivative.path).unwrap();
        assert!(prepared.width() <= MAX_STILL_EMBEDDING_DIMENSION);
        assert!(prepared.height() <= MAX_STILL_EMBEDDING_DIMENSION);
    }

    #[test]
    fn transparent_and_graphic_images_keep_png_derivatives() {
        let directory = tempfile::tempdir().unwrap();
        let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(
            2_000,
            1_000,
            image::Rgba([12, 34, 56, 128]),
        ));
        let (path, mime_type) =
            prepare_still_embedding_derivative(&image, directory.path(), uuid::Uuid::nil(), true)
                .unwrap();
        assert_eq!(mime_type, "image/png");
        assert_eq!(
            path.extension().and_then(|value| value.to_str()),
            Some("png")
        );
        assert!(path.is_file());
    }

    #[test]
    fn native_release_encoders_prepare_video_and_audio_derivatives() {
        let Some(ffmpeg) = resolve_ffmpeg(None) else {
            return;
        };
        let directory = tempfile::tempdir().unwrap();
        let input = directory.path().join("fixture.mkv");
        run_ffmpeg(
            &ffmpeg,
            &[
                "-hide_banner".as_ref(),
                "-loglevel".as_ref(),
                "error".as_ref(),
                "-f".as_ref(),
                "lavfi".as_ref(),
                "-i".as_ref(),
                "testsrc=size=320x180:rate=12:duration=2".as_ref(),
                "-f".as_ref(),
                "lavfi".as_ref(),
                "-i".as_ref(),
                "sine=frequency=440:duration=2".as_ref(),
                "-c:v".as_ref(),
                "mpeg4".as_ref(),
                "-c:a".as_ref(),
                "pcm_s16le".as_ref(),
                "-shortest".as_ref(),
                "-y".as_ref(),
                input.as_os_str(),
            ],
            &CancellationToken::new(),
        )
        .expect("created media fixture");

        let analysis = analyze_video(
            &input,
            "mkv",
            &directory.path().join("thumbs"),
            uuid::Uuid::nil(),
            &ffmpeg,
            &CancellationToken::new(),
        )
        .expect("prepared media derivatives");
        assert!(analysis.embedding_inputs.iter().any(|input| {
            input.mime_type == "video/mp4"
                && input.path.extension().and_then(|value| value.to_str()) == Some("mp4")
                && input.transform == EmbeddingTransform::VideoTranscode
                && input.scope == "whole_file"
        }));
        assert!(analysis.embedding_inputs.iter().any(|input| {
            input.mime_type == "audio/mp4"
                && input.path.extension().and_then(|value| value.to_str()) == Some("m4a")
                && input.transform == EmbeddingTransform::AudioTranscode
                && input.scope == "whole_file"
        }));
        assert!(analysis
            .embedding_inputs
            .iter()
            .all(|input| input.path.is_file()));

        let efficient_audio_path = analysis
            .embedding_inputs
            .iter()
            .find(|input| input.modality == "audio")
            .unwrap()
            .path
            .clone();
        let efficient_audio = analyze_audio(
            &efficient_audio_path,
            "m4a",
            &directory.path().join("efficient-audio-thumbs"),
            uuid::Uuid::new_v4(),
            &ffmpeg,
            &CancellationToken::new(),
        )
        .expect("kept efficient M4A original");
        assert_eq!(
            efficient_audio.embedding_transform,
            EmbeddingTransform::Original
        );
        assert_eq!(
            efficient_audio.embedding_inputs[0].path,
            efficient_audio_path
        );
        assert!(!efficient_audio.embedding_inputs[0].cleanup);

        let audio_input = directory.path().join("fixture.flac");
        run_ffmpeg(
            &ffmpeg,
            &[
                "-hide_banner".as_ref(),
                "-loglevel".as_ref(),
                "error".as_ref(),
                "-i".as_ref(),
                input.as_os_str(),
                "-map".as_ref(),
                "0:a:0".as_ref(),
                "-c:a".as_ref(),
                "flac".as_ref(),
                "-y".as_ref(),
                audio_input.as_os_str(),
            ],
            &CancellationToken::new(),
        )
        .expect("created audio fixture");
        let audio = analyze_audio(
            &audio_input,
            "flac",
            &directory.path().join("audio-thumbs"),
            uuid::Uuid::nil(),
            &ffmpeg,
            &CancellationToken::new(),
        )
        .expect("prepared audio derivative");
        assert!(audio.embedding_inputs.iter().all(|input| {
            input.mime_type == "audio/mp4"
                && input.path.extension().and_then(|value| value.to_str()) == Some("m4a")
                && input.path.is_file()
                && input.transform == EmbeddingTransform::AudioTranscode
                && input.cleanup
        }));

        let native_input = directory.path().join("oversized.mp4");
        run_ffmpeg(
            &ffmpeg,
            &[
                "-hide_banner".as_ref(),
                "-loglevel".as_ref(),
                "error".as_ref(),
                "-i".as_ref(),
                input.as_os_str(),
                "-map".as_ref(),
                "0:v:0".as_ref(),
                "-an".as_ref(),
                "-c:v".as_ref(),
                "mpeg4".as_ref(),
                "-movflags".as_ref(),
                "+faststart".as_ref(),
                "-y".as_ref(),
                native_input.as_os_str(),
            ],
            &CancellationToken::new(),
        )
        .expect("created native video fixture");
        std::fs::OpenOptions::new()
            .write(true)
            .open(&native_input)
            .unwrap()
            .set_len(MAX_ORIGINAL_VIDEO_EMBEDDING_BYTES + 1)
            .unwrap();
        let native = analyze_video(
            &native_input,
            "mp4",
            &directory.path().join("native-thumbs"),
            uuid::Uuid::new_v4(),
            &ffmpeg,
            &CancellationToken::new(),
        )
        .expect("normalized oversized native video");
        let visual = native
            .embedding_inputs
            .iter()
            .find(|input| input.modality == "video")
            .unwrap();
        assert_eq!(visual.transform, EmbeddingTransform::VideoTranscode);
        assert_ne!(visual.path, native_input);
        assert!(visual.cleanup);
        assert!(
            std::fs::metadata(&visual.path).unwrap().len() <= MAX_ORIGINAL_VIDEO_EMBEDDING_BYTES
        );
    }

    #[test]
    #[ignore = "representative media-preparation benchmark; fixtures are prepared by scripts/benchmark-embeddings.ps1"]
    fn benchmark_representative_media_preparation() {
        let fixture_root = std::env::var_os("RECALL_BENCHMARK_FIXTURES")
            .map(PathBuf::from)
            .expect("RECALL_BENCHMARK_FIXTURES must point to benchmark fixtures");
        let output_path = std::env::var_os("RECALL_MEDIA_BENCHMARK_OUTPUT")
            .map(PathBuf::from)
            .expect("RECALL_MEDIA_BENCHMARK_OUTPUT must be set");
        let workers = std::env::var("RECALL_BENCHMARK_WORKERS")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|value| *value > 0)
            .unwrap_or_else(crate::config::media_preparation_concurrency);
        let ffmpeg = resolve_ffmpeg(None);
        let candidates = std::fs::read_dir(&fixture_root)
            .unwrap()
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter_map(|path| {
                let extension = path.extension()?.to_str()?.to_ascii_lowercase();
                let (media_type, _, _) = format_spec(&extension)?;
                if ffmpeg.is_none() && (media_type != MediaType::Image || extension == "gif") {
                    return None;
                }
                Some((path, media_type, extension))
            })
            .collect::<Vec<_>>();
        assert!(
            !candidates.is_empty(),
            "benchmark fixture directory is empty"
        );

        let sequential_output = tempfile::tempdir().unwrap();
        let sequential_started = std::time::Instant::now();
        let mut modality_counts = std::collections::BTreeMap::<String, usize>::new();
        let mut embedding_inputs = 0usize;
        for (path, media_type, extension) in &candidates {
            let analysis = analyze(
                path,
                *media_type,
                extension,
                sequential_output.path(),
                uuid::Uuid::new_v4(),
                ffmpeg.as_deref(),
                &CancellationToken::new(),
            )
            .unwrap_or_else(|error| panic!("could not prepare {}: {error}", path.display()));
            *modality_counts
                .entry(media_type.as_str().to_string())
                .or_default() += 1;
            embedding_inputs += analysis.embedding_inputs.len();
        }
        let sequential_ms = sequential_started.elapsed().as_secs_f64() * 1_000.0;

        let concurrent_output = tempfile::tempdir().unwrap();
        let concurrent_started = std::time::Instant::now();
        std::thread::scope(|scope| {
            for chunk in candidates.chunks(candidates.len().div_ceil(workers)) {
                let output = concurrent_output.path();
                let ffmpeg = ffmpeg.as_deref();
                scope.spawn(move || {
                    for (path, media_type, extension) in chunk {
                        analyze(
                            path,
                            *media_type,
                            extension,
                            output,
                            uuid::Uuid::new_v4(),
                            ffmpeg,
                            &CancellationToken::new(),
                        )
                        .unwrap_or_else(|error| {
                            panic!("could not concurrently prepare {}: {error}", path.display())
                        });
                    }
                });
            }
        });
        let concurrent_ms = concurrent_started.elapsed().as_secs_f64() * 1_000.0;
        let report = serde_json::json!({
            "fixtureCount": candidates.len(),
            "modalityCounts": modality_counts,
            "embeddingInputCount": embedding_inputs,
            "workers": workers,
            "sequentialMs": sequential_ms,
            "concurrentMs": concurrent_ms,
            "speedup": sequential_ms / concurrent_ms,
            "ffmpegAvailable": ffmpeg.is_some()
        });
        std::fs::write(&output_path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
    }
}
