//! The overlays' language: English, or Simplified Chinese. The owner of the
//! menus decides once at the start (`larp_hle`'s settings, by the same rule
//! as F10: `LARP_OVERLAY_LANG`, then `LARP_GAME_LANGUAGE`, then the
//! system's locale) and tells [`set_chinese`]; everything drawn here and
//! the figures the GPU layer words follow it. Numbers and units (FPS, ms,
//! GB, MB) stay as they are.

use std::sync::atomic::{AtomicBool, Ordering};

static CHINESE: AtomicBool = AtomicBool::new(false);

pub fn set_chinese(on: bool) {
    CHINESE.store(on, Ordering::Relaxed);
}

pub fn chinese() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST.get() {
        return on;
    }
    CHINESE.load(Ordering::Relaxed)
}

// Tests run side by side: each picks its language on its own thread.
#[cfg(test)]
thread_local! {
    static TEST: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// `en` in the overlays' language.
pub fn tr(en: &'static str) -> &'static str {
    if chinese() { zh(en).unwrap_or(en) } else { en }
}

/// The English text or the Chinese one, for words made with figures.
pub fn pick(en: String, zh: impl FnOnce() -> String) -> String {
    if chinese() { zh() } else { en }
}

/// Every fixed string of the overlays that has a Chinese text.
pub fn zh(en: &str) -> Option<&'static str> {
    Some(match en {
        // F9.
        "real FPS" => "实际帧率",
        "Frame gen" => "帧生成",
        "1% low" => "1% 低帧",
        "1% low " => "1% 低帧 ",
        "0.1% low" => "0.1% 低帧",
        "Longest, last minute" => "最长 (近一分钟)",
        "VRAM" => "显存",
        "Real frame time" => "实际帧时间",
        "Frame time" => "帧时间",
        "GPU" => "GPU",
        "CPU" => "CPU",
        "Whole PC" => "整机",
        "Busiest thread" => "最忙线程",
        "RAM" => "内存",
        "Copied per frame" => "每帧复制",
        "Windows budget" => "Windows 预算",
        "Shared memory" => "共享显存",
        "Reflex Frame Warp" => "Reflex 帧扭曲",
        "Input age" => "输入延迟",
        "Warp GPU time" => "扭曲 GPU 耗时",
        "Pipelines" => "管线",
        "In progress" => "进行中",
        // Memory pools.
        "Streamed" => "流式纹理",
        "Textures" => "纹理",
        "Geometry" => "几何",
        "Ray tracing" => "光线追踪",
        "Copies" => "副本",
        "Bindings" => "绑定",
        "Frame generation" => "帧生成",
        "Sharpening" => "锐化",
        "Ray Reconstruction" => "光线重建",
        "Upload" => "上传",
        "Readback" => "回读",
        "Other" => "其他",
        // Frame Warp states.
        "Ready" => "就绪",
        "Calibrating" => "校准中",
        "Missing Frame Warp library" => "缺少帧扭曲库",
        // The advisor.
        "VRAM is full" => "显存已满",
        "System memory is low" => "系统内存不足",
        "Shared GPU memory is low" => "共享显存不足",
        "Close background apps" => "关闭后台程序",
        "Preparing shaders" => "着色器编译中",
        "Stutters should ease when this finishes" => "完成后卡顿会减轻",
        "Raise the frame rate limit in F10" => "可在 F10 提高帧率上限",
        "F10 has no higher frame rate limit" => "F10 已无更高的帧率上限",
        "GPU is the limit" => "瓶颈: GPU",
        "CPU is the limit" => "瓶颈: CPU",
        "Turn off Neural Rendering or lower the upscaling mode" => "关闭神经渲染或降低超分模式",
        "Turn on frame generation or lower the upscaling mode" => "开启帧生成或降低超分模式",
        "Turn on upscaling" => "开启超分辨率",
        "Lower the upscaling mode" => "降低超分模式",
        "Close background apps. Lower graphics won't help" => "关闭后台程序；降低画质无济于事",
        "Turn on upscaling, then frame generation" => "先开启超分辨率，再开启帧生成",
        "Turn on frame generation. Lower graphics won't help" => "开启帧生成；降低画质无济于事",
        "Turn off Neural Rendering or lower the texture quality" => "关闭神经渲染或降低纹理质量",
        "Turn off Ray Reconstruction or lower the texture quality" => "关闭光线重建或降低纹理质量",
        "Turn on upscaling or lower the texture quality" => "开启超分辨率或降低纹理质量",
        "Lower the texture quality or upscaling mode" => "降低纹理质量或超分模式",
        "VRAM nearly full" => "显存即将用尽",
        "FPS drops, stutters and blurry textures are likely." => "可能出现掉帧、卡顿和纹理模糊。",
        "The game may stutter or crash. Close background apps or free up disk space." => {
            "游戏可能卡顿或崩溃。请关闭后台程序或释放磁盘空间。"
        }
        "The game may stutter or crash. Close background apps." => "游戏可能卡顿或崩溃。请关闭后台程序。",
        "The game may stutter or show objects late until the shaders are ready." => {
            "着色器就绪前，游戏可能卡顿或物体显示延迟。"
        }
        "Settings" => "设置",
        "Dismiss" => "关闭提示",
        "Performance alerts dismissed until you restart the game." => "性能提示已关闭，重启游戏前不再显示。",
        // The pipelines' progress.
        "Compiling pipelines" => "正在编译管线",
        // F10's own words.
        "Close" => "关闭",
        "VRAM in use" => "显存占用",
        "Reset to default" => "恢复默认",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_panels_draw_and_english_stays_the_default() {
        use crate::perf::{Cpu, FrameGeneration, Full, Lows, PerfView, Pipelines};
        use crate::{Pool, Theme, Vram};
        assert_eq!(tr("VRAM"), "VRAM");
        let view = PerfView {
            fps: Some(60.0), frame_ms: Some(16.7), frames_ms: vec![16.7; 120],
            frame_generation: Some(FrameGeneration { backend: String::new(), ratio: 2.0, fps: 120.0 }),
            render: Some(([1280, 720], [1920, 1080])),
            lows: Some(Lows { one_percent_ms: 20.0, tenth_percent_ms: 25.0, longest_ms: 40.0 }),
            full: Some(Box::new(Full {
                cpu: Some(Cpu { own: 40.0, pc: 60.0, busiest_thread: Some(90.0) }),
                vram: Some(Vram { used: 6 << 30, target: Some(7 << 30), budget: 8 << 30,
                    pools: vec![Pool { name: tr("Textures").into(), bytes: 2 << 30 }] }),
                pipelines: Pipelines { ready: 10, making: 1, queued: 2 },
                ..Full::default()
            })),
            ..PerfView::default()
        };
        let english = view.draw(&Theme::EMBER, 1.0);
        TEST.set(Some(true));
        assert_eq!(tr("VRAM"), "显存");
        let chinese = view.draw(&Theme::EMBER, 1.0);
        TEST.set(None);
        assert_eq!((english.width, english.height), (chinese.width, chinese.height));
    }
}
