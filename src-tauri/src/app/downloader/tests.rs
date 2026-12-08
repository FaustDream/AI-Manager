//! 媒体下载域的契约测试：只验证参数拼装、映射与持久化，不联网、不起真实下载。

use super::engine::{
    build_analyze_args, build_download_args, is_python_zipapp, launch_spec, parse_metadata,
    parse_progress_line, resolve_ytdlp, sanitize_error, DownloadArgs,
};
use super::store::Store;
use super::types::{DownloadType, DownloaderSettings, DownloaderTask, TaskStatus};
use crate::app::clock::{Clock, SystemClock};
use serde_json::json;

fn temp_store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().expect("临时目录应可创建");
    let store = Store::open_at(&dir.path().join("downloader.db")).expect("临时库应可建");
    (dir, store)
}

fn sample_task(id: &str) -> DownloaderTask {
    DownloaderTask::new(
        id.to_string(),
        "https://example.com/watch?v=1".to_string(),
        DownloadType::VideoWithAudio,
        String::new(),
        SystemClock.now().to_rfc3339(),
    )
}

#[test]
fn store_persists_task_state_machine() {
    let (_dir, store) = temp_store();
    let mut task = sample_task("dl-1");
    store.insert(&task).expect("插入应成功");

    let loaded = store.get("dl-1").unwrap().expect("应能取回任务");
    assert_eq!(loaded.status, TaskStatus::Pending);
    assert_eq!(loaded.download_type, DownloadType::VideoWithAudio);

    task.status = TaskStatus::Downloading;
    task.progress = 37.5;
    task.speed_text = "1.20MiB/s".into();
    store.save(&task).expect("运行中状态应写回");
    let loaded = store.get("dl-1").unwrap().unwrap();
    assert_eq!(loaded.status, TaskStatus::Downloading);
    assert_eq!(loaded.progress, 37.5);
    assert_eq!(loaded.speed_text, "1.20MiB/s");

    task.status = TaskStatus::Done;
    task.progress = 100.0;
    store.save(&task).expect("完成状态应写回");
    let all = store.list().unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].status, TaskStatus::Done);
    assert_eq!(all[0].progress, 100.0);

    assert!(store.delete("dl-1").unwrap());
    assert!(store.get("dl-1").unwrap().is_none());
    store.insert(&task).unwrap();
    assert_eq!(store.clear().unwrap(), 1);
    assert!(store.list().unwrap().is_empty());
}

#[test]
fn settings_roundtrip_in_independent_db() {
    let (dir, store) = temp_store();
    let defaults = store.settings_get().unwrap();
    assert!(defaults.output_dir.is_empty());
    assert!(defaults.yt_dlp_path.is_empty());

    let custom = DownloaderSettings {
        output_dir: dir.path().join("out").to_string_lossy().into_owned(),
        yt_dlp_path: dir.path().join("fake-ytdlp").to_string_lossy().into_owned(),
        ffmpeg_path: String::new(),
    };
    store.settings_set(&custom).unwrap();

    let reopened = Store::open_at(&dir.path().join("downloader.db")).unwrap();
    let loaded = reopened.settings_get().unwrap();
    assert_eq!(loaded.output_dir, custom.output_dir);
    assert_eq!(loaded.yt_dlp_path, custom.yt_dlp_path);
}

#[test]
fn analyze_args_use_single_json_and_mock_metadata_is_mapped() {
    let args = build_analyze_args("https://example.com/v");
    assert!(args.contains(&"--dump-single-json".to_string()));
    assert!(args.contains(&"--no-playlist".to_string()));
    assert_eq!(args.last().unwrap(), "https://example.com/v");

    // 假 analyzer 输出：带签名直链的 format.url 绝不能被带进前端载荷。
    let raw = json!({
        "webpage_url": "https://example.com/v",
        "title": "  测试视频  ",
        "uploader": "作者",
        "duration": 125.5,
        "thumbnail": "https://img.example.com/c.jpg",
        "extractor_key": "Bilibili",
        "formats": [
            {
                "format_id": "3016",
                "format_note": "1080P 高码率",
                "width": 1920,
                "height": 1080,
                "fps": 30,
                "ext": "mp4",
                "vcodec": "av01",
                "acodec": "none",
                "url": "https://cdn.example.com/sign?token=SECRET_TOKEN"
            },
            {
                "format_id": "30280",
                "height": 0,
                "ext": "m4a",
                "vcodec": "none",
                "acodec": "mp4a"
            },
            { "ext": "mp4" }
        ]
    });
    let media = parse_metadata(&raw).unwrap();
    assert_eq!(media.title, "测试视频");
    assert_eq!(media.author, "作者");
    assert_eq!(media.duration, 125.5);
    assert_eq!(media.site, "Bilibili");
    assert_eq!(media.formats.len(), 2);
    assert_eq!(media.formats[0].resolution_label, "1080p");
    assert!(media.formats[0].is_video_only);
    assert!(media.formats[1].is_audio_only);
    let serialized = serde_json::to_string(&media).unwrap();
    assert!(!serialized.contains("SECRET_TOKEN"), "签名直链不得进入界面载荷");
    assert!(!serialized.contains("cdn.example.com"));
}

#[test]
fn analyze_requires_title() {
    let err = parse_metadata(&json!({ "formats": [] })).unwrap_err();
    assert_eq!(err.kind, crate::app::error::ErrorKind::Invalid);
}

#[test]
fn download_args_cover_three_supported_types() {
    let base = DownloadArgs {
        url: "https://example.com/v",
        format_id: None,
        download_type: DownloadType::VideoWithAudio,
        output_dir: "C:/out/ dir/",
        ffmpeg_path: None,
    };
    let merged = build_download_args(&base).unwrap();
    assert!(merged.contains(&"b".to_string()), "无 FFmpeg 时退回单格式");
    assert!(!merged.iter().any(|a| a == "--extract-audio"));
    assert!(merged.contains(&"C:/out/ dir/%(title)s.%(ext)s".to_string()));
    assert_eq!(merged.last().unwrap(), "https://example.com/v");

    let with_ffmpeg = DownloadArgs {
        ffmpeg_path: Some("C:/tools/ffmpeg.exe"),
        ..base.clone()
    };
    let merged = build_download_args(&with_ffmpeg).unwrap();
    assert!(merged.contains(&"bv*+ba/b".to_string()));
    assert!(merged.contains(&"--ffmpeg-location".to_string()));

    let video_only = build_download_args(&DownloadArgs {
        download_type: DownloadType::VideoOnly,
        ..base.clone()
    })
    .unwrap();
    assert!(video_only.contains(&"bv*/b".to_string()));

    let audio_only = build_download_args(&DownloadArgs {
        download_type: DownloadType::AudioOnly,
        ..base.clone()
    })
    .unwrap();
    assert!(audio_only.contains(&"ba/b".to_string()));
    assert!(!audio_only.iter().any(|a| a == "--extract-audio"));

    let audio_with_ffmpeg = build_download_args(&DownloadArgs {
        download_type: DownloadType::AudioOnly,
        ..with_ffmpeg.clone()
    })
    .unwrap();
    assert!(audio_with_ffmpeg.iter().any(|a| a == "--extract-audio"));
    assert!(audio_with_ffmpeg.iter().any(|a| a == "mp3"));

    let explicit = build_download_args(&DownloadArgs {
        format_id: Some(" 137 "),
        ..base
    })
    .unwrap();
    assert!(explicit.contains(&"137".to_string()), "显式格式 id 应去掉空白并优先");

    let cover = build_download_args(&DownloadArgs {
        download_type: DownloadType::Cover,
        ..with_ffmpeg
    });
    assert!(cover.is_err(), "COVER 尚未实现，应给明确错误");
}

#[test]
fn progress_lines_are_parsed_without_guessing() {
    let sample = parse_progress_line(
        "[download]  42.7% of    1.20MiB at  512.00KiB/s ETA 00:03",
    )
    .unwrap();
    assert_eq!(sample.percent, 42.7);
    assert_eq!(sample.speed, "512.00KiB/s");
    assert_eq!(sample.eta, "00:03");
    assert!(parse_progress_line("[download] Destination: x.mp4").is_none());
    assert!(parse_progress_line("ERROR: something went wrong").is_none());
}

#[test]
fn ytdlp_resolution_prefers_configured_then_resource() {
    let dir = tempfile::tempdir().unwrap();
    let fake = dir.path().join("my-ytdlp");
    std::fs::write(&fake, b"fake").unwrap();
    assert_eq!(resolve_ytdlp(fake.to_str().unwrap()).unwrap(), fake);

    let missing = dir.path().join("not-there");
    assert!(resolve_ytdlp(missing.to_str().unwrap()).is_err());

    // 未配置时应落到随包资源（资产已复制进 src-tauri/resources/）。
    let bundled = resolve_ytdlp("").expect("随包 yt-dlp 应可用");
    assert!(bundled.is_file());
}

#[test]
fn python_zipapp_is_launched_through_interpreter() {
    let dir = tempfile::tempdir().unwrap();
    let zipapp = dir.path().join("yt-dlp");
    std::fs::write(&zipapp, b"#!/usr/bin/env python3\nPK\x03\x04fake").unwrap();
    let native = dir.path().join("yt-dlp.exe");
    std::fs::write(&native, b"MZfake-pe").unwrap();

    assert!(is_python_zipapp(&zipapp));
    assert!(!is_python_zipapp(&native));

    let python = dir.path().join("python.exe");
    let (program, prefix) = launch_spec(&zipapp, &python);
    assert_eq!(program, python);
    assert_eq!(prefix, vec![zipapp.to_string_lossy().into_owned()]);

    let (program, prefix) = launch_spec(&native, &python);
    assert_eq!(program, native);
    assert!(prefix.is_empty(), "原生 exe 不应塞脚本路径参数");
}

#[test]
fn error_text_redacts_signed_urls() {
    let raw = "ERROR: cannot download https://cdn.example.com/v?id=1&token=SECRET_TOKEN size=1";
    let cleaned = sanitize_error(raw);
    assert!(!cleaned.contains("SECRET_TOKEN"));
    assert!(!cleaned.contains("cdn.example.com"));
    assert!(cleaned.contains("[URL已隐藏]"));
    assert!(cleaned.contains("ERROR: cannot download"));
}

#[test]
fn wire_names_match_frontend_contract() {
    assert_eq!(serde_json::to_string(&TaskStatus::Pending).unwrap(), "\"pending\"");
    assert_eq!(serde_json::to_string(&TaskStatus::Downloading).unwrap(), "\"downloading\"");
    assert_eq!(serde_json::to_string(&TaskStatus::Done).unwrap(), "\"done\"");
    assert_eq!(serde_json::to_string(&TaskStatus::Error).unwrap(), "\"error\"");
    assert_eq!(serde_json::to_string(&TaskStatus::Canceled).unwrap(), "\"canceled\"");
    assert_eq!(
        serde_json::to_string(&DownloadType::VideoWithAudio).unwrap(),
        "\"VIDEO_WITH_AUDIO\""
    );
    assert_eq!(DownloadType::parse("AUDIO_ONLY").unwrap(), DownloadType::AudioOnly);
    assert_eq!(TaskStatus::parse("running").unwrap(), TaskStatus::Downloading);
    assert!(TaskStatus::Done.is_terminal());
    assert!(!TaskStatus::Downloading.is_terminal());
}
