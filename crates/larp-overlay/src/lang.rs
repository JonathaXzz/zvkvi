//! The overlays' language: English, Simplified Chinese or (ZvkVI)
//! Brazilian Portuguese. The owner of the menus decides once at the start
//! (`larp_hle`'s settings, by the same rule as F10: `LARP_OVERLAY_LANG`,
//! then `LARP_GAME_LANGUAGE`, then the system's locale) and tells
//! [`set_chinese`] or [`set_portuguese`]; everything drawn here and the
//! figures the GPU layer words follow it. Numbers and units (FPS, ms, GB,
//! MB) stay as they are.

use std::sync::atomic::{AtomicU8, Ordering};

const ENGLISH: u8 = 0;
const CHINESE: u8 = 1;
const PORTUGUESE: u8 = 2;

static LANG: AtomicU8 = AtomicU8::new(ENGLISH);

fn set(language: u8, on: bool) {
    if on {
        LANG.store(language, Ordering::Relaxed);
    } else {
        let _ = LANG.compare_exchange(language, ENGLISH, Ordering::Relaxed, Ordering::Relaxed);
    }
}

pub fn set_chinese(on: bool) {
    set(CHINESE, on);
}

/// ZvkVI: F9, F10 and the notices in Brazilian Portuguese.
pub fn set_portuguese(on: bool) {
    set(PORTUGUESE, on);
}

fn current() -> u8 {
    #[cfg(test)]
    if let Some(language) = TEST.get() {
        return language;
    }
    LANG.load(Ordering::Relaxed)
}

pub fn chinese() -> bool {
    current() == CHINESE
}

pub fn portuguese() -> bool {
    current() == PORTUGUESE
}

// Tests run side by side: each picks its language on its own thread.
#[cfg(test)]
thread_local! {
    static TEST: std::cell::Cell<Option<u8>> = const { std::cell::Cell::new(None) };
}

/// `en` in the overlays' language.
pub fn tr(en: &'static str) -> &'static str {
    match current() {
        CHINESE => zh(en).unwrap_or(en),
        PORTUGUESE => pt(en).unwrap_or(en),
        _ => en,
    }
}

/// The English text or the Chinese one, for words made with figures. In
/// Portuguese the English is reworded ([`pt_words`]).
pub fn pick(en: String, zh: impl FnOnce() -> String) -> String {
    match current() {
        CHINESE => zh(),
        PORTUGUESE => pt_words(&en),
        _ => en,
    }
}

/// The English pieces of the words made with figures ([`pick`]), in
/// Portuguese. The figures between them stay as they are.
const PT_WORDS: &[(&str, &str)] = &[
    ("Limiter bar hidden. Press ", "Barra de limite escondida. Aperte "),
    (" to show it again.", " para mostrar de novo."),
    ("System memory is low, ", "Memória do sistema baixa, "),
    ("Shared GPU memory nearly full, ", "Memória compartilhada da GPU quase cheia, "),
    ("VRAM nearly full, ", "VRAM quase cheia, "),
    ("Preparing shaders, ", "Preparando shaders, "),
    ("Capped at ", "Limitado a "),
    (" pipelines ready", " pipelines prontos"),
    (" building, ", " compilando, "),
    (" queued", " na fila"),
    (" GB left", " GB restantes"),
    (" left", " restantes"),
    ("% busy", "% ocupada"),
    (" ready", " prontos"),
    (" of ", " de "),
];

/// `en`, made with figures, in Portuguese.
pub fn pt_words(en: &str) -> String {
    let mut text = en.to_owned();
    for (from, to) in PT_WORDS {
        if text.contains(from) {
            text = text.replace(from, to);
        }
    }
    text
}

/// ZvkVI: every fixed string of the overlays, in Brazilian Portuguese.
pub fn pt(en: &str) -> Option<&'static str> {
    Some(match en {
        // F9.
        "real FPS" => "FPS real",
        "Frame gen" => "Geração de quadros",
        "1% low" => "1% mínimo",
        "1% low " => "1% mínimo ",
        "0.1% low" => "0,1% mínimo",
        "Longest, last minute" => "Maior, último minuto",
        "VRAM" => "VRAM",
        "Real frame time" => "Tempo de quadro real",
        "Frame time" => "Tempo de quadro",
        "GPU" => "GPU",
        "CPU" => "CPU",
        "Whole PC" => "PC inteiro",
        "Busiest thread" => "Thread mais ocupada",
        "RAM" => "RAM",
        "Copied per frame" => "Copiado por quadro",
        "Windows budget" => "Limite do Windows",
        "Shared memory" => "Memória compartilhada",
        "Reflex Frame Warp" => "Reflex Frame Warp",
        "Input age" => "Atraso de entrada",
        "Warp GPU time" => "Tempo de GPU do warp",
        "Pipelines" => "Pipelines",
        "In progress" => "Em andamento",
        // Memory pools.
        "Streamed" => "Carregadas",
        "Textures" => "Texturas",
        "Geometry" => "Geometria",
        "Ray tracing" => "Ray tracing",
        "Copies" => "Cópias",
        "Bindings" => "Vínculos",
        "Frame generation" => "Geração de quadros",
        "Sharpening" => "Nitidez",
        "Ray Reconstruction" => "Ray Reconstruction",
        "Upload" => "Envio",
        "Readback" => "Leitura",
        "Other" => "Outros",
        // Frame Warp states.
        "Ready" => "Pronto",
        "Calibrating" => "Calibrando",
        "Missing Frame Warp library" => "Falta a biblioteca do Frame Warp",
        // The advisor.
        "VRAM is full" => "VRAM cheia",
        "System memory is low" => "Memória do sistema baixa",
        "Shared GPU memory is low" => "Memória compartilhada da GPU baixa",
        "Close background apps" => "Feche os programas em segundo plano",
        "Preparing shaders" => "Preparando shaders",
        "Stutters should ease when this finishes" => "As travadinhas devem diminuir quando terminar",
        "Raise the frame rate limit in F10" => "Aumente o limite de FPS no F10",
        "F10 has no higher frame rate limit" => "O F10 não tem limite de FPS maior",
        "GPU is the limit" => "A GPU é o limite",
        "CPU is the limit" => "O processador é o limite",
        "Turn off Neural Rendering or lower the upscaling mode" => "Desligue a renderização neural ou baixe o modo do upscaler",
        "Turn on frame generation or lower the upscaling mode" => "Ligue a geração de quadros ou baixe o modo do upscaler",
        "Turn on upscaling" => "Ligue o upscaler",
        "Lower the upscaling mode" => "Baixe o modo do upscaler",
        "Close background apps. Lower graphics won't help" => "Feche os programas em segundo plano. Baixar os gráficos não ajuda",
        "Turn on upscaling, then frame generation" => "Ligue o upscaler e depois a geração de quadros",
        "Turn on frame generation. Lower graphics won't help" => "Ligue a geração de quadros. Baixar os gráficos não ajuda",
        "Turn off Neural Rendering or lower the texture quality" => "Desligue a renderização neural ou baixe a qualidade das texturas",
        "Turn off Ray Reconstruction or lower the texture quality" => "Desligue o Ray Reconstruction ou baixe a qualidade das texturas",
        "Turn on upscaling or lower the texture quality" => "Ligue o upscaler ou baixe a qualidade das texturas",
        "Lower the texture quality or upscaling mode" => "Baixe a qualidade das texturas ou o modo do upscaler",
        "VRAM nearly full" => "VRAM quase cheia",
        "FPS drops, stutters and blurry textures are likely." => "Quedas de FPS, travadinhas e texturas borradas são prováveis.",
        "The game may stutter or crash. Close background apps or free up disk space." => {
            "O jogo pode travar ou fechar. Feche os programas em segundo plano ou libere espaço no disco."
        }
        "The game may stutter or crash. Close background apps." => {
            "O jogo pode travar ou fechar. Feche os programas em segundo plano."
        }
        "The game may stutter or show objects late until the shaders are ready." => {
            "O jogo pode travar ou mostrar objetos atrasados até os shaders ficarem prontos."
        }
        "Settings" => "Configurações",
        "Dismiss" => "Dispensar",
        "Performance alerts dismissed until you restart the game." => "Alertas de desempenho dispensados até você reiniciar o jogo.",
        // The pipelines' progress.
        "Compiling pipelines" => "Compilando pipelines",
        // F10's own words.
        "Close" => "Fechar",
        "VRAM in use" => "VRAM em uso",
        "Reset to default" => "Restaurar padrão",
        _ => return None,
    })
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
        TEST.set(Some(CHINESE));
        assert_eq!(tr("VRAM"), "显存");
        let chinese = view.draw(&Theme::EMBER, 1.0);
        TEST.set(None);
        assert_eq!((english.width, english.height), (chinese.width, chinese.height));
    }

    #[test]
    fn portuguese_covers_every_chinese_word_and_rewords_figures() {
        // Every word that has a Chinese text has a Portuguese one.
        let source = include_str!("lang.rs");
        let zh_table = &source[source.find("pub fn zh(").unwrap()..];
        let zh_table = &zh_table[..zh_table.find("_ => return None").unwrap()];
        for line in zh_table.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix('"') && let Some(end) = rest.find("\" =>") {
                let en = &rest[..end];
                assert!(pt(en).is_some(), "missing Portuguese for {en:?}");
            }
        }
        TEST.set(Some(PORTUGUESE));
        assert_eq!(tr("Textures"), "Texturas");
        assert_eq!(pick("12 of 40 pipelines ready".into(), String::new), "12 de 40 pipelines prontos");
        assert_eq!(pick("3 building, 9 queued".into(), String::new), "3 compilando, 9 na fila");
        assert_eq!(pick("System memory is low, 1.2 GB left".into(), String::new), "Memória do sistema baixa, 1.2 GB restantes");
        assert_eq!(pick("GPU 97% busy".into(), String::new), "GPU 97% ocupada");
        TEST.set(None);
    }
}
