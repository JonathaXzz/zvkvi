//! Simplified Chinese localization for the in-game F10 settings menu.
//!
//! Activated automatically when:
//! 1. `LARP_OVERLAY_LANG` starts with `zh` (passed by the launcher from its UI language),
//! 2. `LARP_GAME_LANGUAGE` starts with `zh` (when `LARP_OVERLAY_LANG` is unset), or
//! 3. The host Windows user locale starts with `zh` (when neither override is set).

use std::sync::OnceLock;


fn is_zh_tag(tag: &str) -> bool {
    let t = tag.trim();
    t.len() >= 2 && t[..2].eq_ignore_ascii_case("zh")
}

/// Returns `true` when the F10 menu should be displayed in Chinese.
pub(super) fn enabled() -> bool {
    static ZH: OnceLock<bool> = OnceLock::new();
    *ZH.get_or_init(|| {
        if let Ok(val) = std::env::var("LARP_OVERLAY_LANG") {
            let trimmed = val.trim();
            if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("auto") {
                return is_zh_tag(trimmed);
            }
        }
        if let Some(locale) = crate::modules::kernel::game_language_override() {
            return is_zh_tag(locale);
        }
        #[cfg(windows)]
        {
            let mut buf = [0u16; 85];
            let len = crate::modules::kernel::GetUserDefaultLocaleName(
                buf.as_mut_ptr(),
                buf.len() as i32,
            );
            if len > 1 {
                let locale = String::from_utf16_lossy(&buf[..(len as usize - 1)]);
                return is_zh_tag(&locale);
            }
        }
        false
    })
}

/// Translates a setting's `(label, about)` by its key.
pub(super) fn setting(key: &str) -> Option<(&'static str, &'static str)> {
    Some(match key {
        // Picture page
        "resolution" => (
            "分辨率",
            "游戏输出分辨率：决定窗口大小、后备缓冲区与渲染目标尺寸。",
        ),
        "display_mode" => (
            "显示模式",
            "无边框：铺满屏幕且支持直接翻转与瞬切(默认)。窗口化：标准可移动窗口。游戏中可按 Alt+Enter 切换。",
        ),
        "hdr" => (
            "HDR10",
            "HDR10 输出 (BT.2020 PQ)。需先在 Windows 显示设置中开启 HDR，否则自动回退到 SDR。",
        ),
        "hdr_peak_brightness" => (
            "HDR 峰值亮度",
            "HDR 下最亮高光的亮度 (尼特)。请设为显示器的峰值亮度，游戏默认 1000。",
        ),
        "hdr_black_level" => (
            "HDR 黑位",
            "HDR 下暗部的深浅。数值越低黑色越深，游戏默认 50。",
        ),
        "hdr_brightness" => (
            "HDR 画面亮度",
            "HDR 下画面的整体亮度，高光不会超过峰值亮度。游戏默认 50。",
        ),
        "hdr_paper_white" => (
            "HDR 界面亮度",
            "HDR 下 HUD、游戏菜单以及 F9/F10 叠加层的亮度 (尼特)，默认 150。",
        ),
        "frame_rate" => (
            "帧率上限",
            "目标每秒帧数：控制游戏请求的帧间隔与游戏时钟最小步进。",
        ),
        "upscaler" => (
            "超分辨率",
            "画面超分方案：NVIDIA DLSS 或 AMD FSR (支持卡用 FSR 4，否则 FSR 3.1)；关闭则使用游戏自带渲染。",
        ),
        "upscaler_mode" => (
            "超分模式",
            "DLSS/FSR 渲染比例：原生 1.0 (仅 Series X)、超高质量 0.77、质量 0.67、平衡 0.58、性能 0.5、超级性能 0.33。",
        ),
        "upscaler_sharpening" => (
            "超分锐化",
            "超分画面锐化强度 (关至 1.0)：DLSS/XeSS 下使用所选滤镜，FSR 下使用自带 RCAS (选 NIS 时改用 NIS)。",
        ),
        "upscaler_sharpener" => (
            "锐化滤镜",
            "AMD RCAS (防振铃+降噪，默认) 或 NVIDIA NIS 适用于 DLSS、XeSS 和 FSR；AMD CAS (对比度自适应微对比度) 仅适用于 DLSS/XeSS。实时生效。",
        ),
        "fsr_version" => (
            "FSR 版本",
            "FSR 超分时使用的 AMD FSR 版本：FSR 4 或 FSR 3.1。默认 RX 9000 (RDNA 4) 使用 FSR 4，其余显卡使用 FSR 3.1。",
        ),
        "neural_rendering" => (
            "神经渲染 (DLSS 5)",
            "实验性功能。在 FSR 或 XeSS 输出上运行 DLSS 5 神经渲染网络。支持 RX 7000 和 RX 9000 系列，需要用你自己的 nvngx_dlssnr.dll 提取模型。",
        ),
        "neural_rendering_scale" => (
            "神经渲染分辨率",
            "设置网络的运行分辨率。数值越低，显卡负担越小，细节也越少。输出分辨率不变。",
        ),
        "neural_reuse" => (
            "神经渲染帧复用",
            "网络每运行一帧后，重建的帧数。占用更多显存，换取更高帧数；快速运动时画质下降，帧时间也不够均匀。",
        ),
        "neural_style" => (
            "神经渲染风格",
            "网络的画面风格：标准、自然（更柔和的调色）或电影感（电影式调色）。立即生效。",
        ),
        "neural_intensity" => (
            "神经渲染强度",
            "网络增强效果的强度：0 不增强，1 网络原本的强度，2 加倍。",
        ),
        "neural_local_structure" => (
            "神经渲染局部细节",
            "网络加上的表面细节：越低越平滑，越高细节越多。",
        ),
        "neural_local_tone" => (
            "神经渲染局部色调",
            "网络加上的局部对比和光影：越低越平，越高对比越强。",
        ),
        "neural_auto_mask" => (
            "神经渲染皮肤蒙版",
            "自动找出皮肤并单独处理，让脸部可以有自己的质感（见皮肤质感）。",
        ),
        "neural_skin_structure" => (
            "神经渲染皮肤质感",
            "开启皮肤蒙版时皮肤上的细节：-1 与画面其他部分相同，0 光滑，1 细节最多。",
        ),
        "ray_reconstruction" => (
            "光线重建",
            "使用 DLSS 对光追反射与阴影降噪。需要 nvngx_dlssd.dll，启动时配置空间滤波器。",
        ),
        "frame_generation" => (
            "帧生成",
            "在游戏帧之间生成插帧 (2x 至 4x，或实验性 6x；FSR 为 2x，DLSS 最高 4x，6x 仅 XeSS 支持且显卡负担更重；XeSS 运行时可即时切换)。需开启 DLSS/FSR/XeSS 超分。",
        ),
        "frame_generator" => (
            "帧生成器",
            "插帧后端：NVIDIA DLSS (RTX 40/50 或解锁器)、AMD FSR (任意显卡 2x) 或 Intel XeSS (2x 至 4x，及实验性 6x)。切换后短暂停顿即可生效。",
        ),
        "hud_outside_generation" => (
            "插帧不含 HUD",
            "开启：只对游戏画面插帧，地图、图标和文字保持清晰、无拖影，并随游戏真实帧更新。关闭：HUD 一同插帧，移动更平滑，但可能模糊变形。XeSS 即时生效；FSR 与 DLSS 始终不含 HUD。",
        ),
        "reflex" => (
            "NVIDIA Reflex",
            "降低输入延迟：让驱动尽可能晚地提交每帧逻辑。增强模式还会锁定显卡最高频率 (仅 NVIDIA)。",
        ),
        "anti_lag" => (
            "AMD Anti-Lag 2",
            "在每帧游戏逻辑前按 AMD 驱动建议同步等待以降低延迟 (仅 AMD 显卡)。",
        ),
        "frame_warp" => (
            "Reflex 2 帧扭曲 (实验性)",
            "实验性：基于最新鼠标输入对已渲染帧进行视角重投影以降低延迟。",
        ),
        "frame_warp_reach" => (
            "帧扭曲幅度",
            "帧扭曲每帧最多转动的角度 (第三人称、载具和低帧率时更小)。超过 1.9 边缘拖影会增多。",
        ),
        "texture_detail" => (
            "纹理细节",
            "控制游戏流式加载的纹理最高清晰度等级；较低选项可显著节省显存。",
        ),
        "anisotropic_filtering" => (
            "各向异性过滤",
            "让斜角观看的道路、地面和墙面保持清晰。游戏本身混用 2x 到 8x；16x 最清晰。更改后下次启动会更久。",
        ),
        "depth_of_field" => (
            "景深",
            "实验性。关闭：移除景深模糊，画面全程保持清晰对焦。",
        ),
        "rain_fix" => (
            "雨水修复 (F10 覆盖)",
            "默认跟随启动器。选开或关会立即覆盖。任务和过场动画保留它们自己的雨。",
        ),
        "swap_face_buttons" => (
            "交换 A/B 和 X/Y",
            "在游戏和本菜单中使用任天堂手柄的按键布局。键盘映射不变。",
        ),
        "first_person" => (
            "第一人称视角",
            "在步行和驾驶时切换至第一人称视角。也可按 F7 或使用相机菜单中的第一人称提示切换 (仅 1.0.2.1)。",
        ),
        "first_person_fov" => (
            "第一人称视野",
            "16:9 下的基础水平视野角度，瞄准缩放仍然有效。",
        ),
        "vignette" => (
            "暗角",
            "实验性。关闭：不再压暗画面四角 (最终合成通道会略微变慢)。",
        ),
        "aim_vignette" => (
            "瞄准与高速暗角",
            "实验性 (仅 1.0.2.1)。关闭：瞄准或高速移动时不显示暗角，曝光也保持不变。",
        ),
        "dark_edges" => (
            "屏幕边缘压暗",
            "实验性 (部分支持)：若出现方块伪影请重新开启。关闭：不再压暗屏幕上下左右边缘。",
        ),
        "heat_haze" => (
            "热浪扭曲",
            "实验性。关闭：跳过热浪扭曲效果，同时保留天空与大气渲染。",
        ),
        "draw_scale" => (
            "绘制距离缩放",
            "缩放物体与草地细节距离；低于 100% 时提高小物体剔除，实时降低 CPU 绘制调用。",
        ),
        "crowd_density" => (
            "人群密度",
            "实时缩放环境行人生成密度 (0% 至 150%)，可降低 CPU AI 与渲染负载 (1.0.2.1)。",
        ),
        "traffic_density" => (
            "车流密度",
            "实时缩放道路与停放车辆生成密度 (0% 至 150%)，可降低 CPU 模拟与渲染负载 (1.0.2.1)。",
        ),
        "panel_scale" => (
            "性能浮层大小",
            "F9 性能浮层及其文字的大小。过大时会自动缩小以适应屏幕。",
        ),
        "panel_position" => ("性能浮层位置", "F9 性能浮层显示在屏幕的哪个角落。"),
        "menu_scale" => ("设置菜单大小", "调整 F10 菜单及其文字的大小，菜单始终居中。"),
        "overlay_opacity" => (
            "浮层不透明度",
            "数值越低，F9、F10 与提示背后透出的游戏画面越多；文字保持清晰。",
        ),
        "perf_alerts" => (
            "性能提示",
            "自动：仅在显存、内存或着色器编译拖低帧率时提醒 (F11 关闭)。始终：在屏幕顶部显示限制帧率的因素。关：不提示。",
        ),
        "scaling_mode" => (
            "游戏原生渲染比例",
            "游戏自身渲染分辨率占输出尺寸的比例；开启 DLSS 或 FSR 时由超分接管。",
        ),
        "taa" => (
            "时间抗锯齿 (TAA)",
            "游戏自带时间抗锯齿：0 为关闭，大于 0 为开启 (游戏默认为 1)。",
        ),
        "motion_blur" => ("动态模糊", "游戏自带动态模糊开关。"),
        "motion_blur_limit" => (
            "动态模糊上限",
            "动态模糊的最大拖影长度上限 (游戏默认为 16)。",
        ),
        "motion_blur_scale" => (
            "动态模糊强度",
            "动态模糊强度系数，乘以模糊长度 (游戏默认为 1)。",
        ),
        "gamma" => (
            "伽马值",
            "画面伽马值，游戏默认 15 对应 2.4 (计算公式: 伽马 x 0.0533 + 1.6)。",
        ),
        "sync_interval" => (
            "垂直同步间隔",
            "每帧等待的显示器刷新次数；仅在帧率上限设为 0 时控制帧率。",
        ),
        "left_stick_sensitivity" => (
            "左摇杆灵敏度",
            "仅限手柄。低于 100% 时，推到底的移动与转向幅度会减小。",
        ),
        "left_stick_curve" => (
            "左摇杆响应曲线",
            "仅限手柄。二次曲线让小幅推动更柔和，推到底时不变。",
        ),
        "right_stick_sensitivity" => (
            "右摇杆灵敏度",
            "仅限手柄。低于 100% 时，推到底的镜头转动会变慢。",
        ),
        "right_stick_curve" => (
            "右摇杆响应曲线",
            "仅限手柄。二次曲线让小幅推动更柔和，推到底时不变。",
        ),

        // Untested page
        "desired_fps" => ("期望帧率", "游戏在帧率上限外保留的目标帧率 (未发现读取处)。"),
        "directional_shadow_quality" => ("太阳阴影质量", "太阳光方向阴影的质量等级。"),
        "global_illumination_quality" => ("全局光照质量", "全局光照 (GI) 的质量等级。"),
        "graphics_quality_preset" => ("画质预设编号", "游戏内部画质预设编号 (未发现读取处)。"),
        "lighting_quality" => ("光照质量", "场景光照渲染质量等级。"),
        "local_shadow_quality" => ("局部阴影质量", "局部光源阴影的质量等级。"),
        "mirror_quality" => ("镜面反射质量", "镜面反射渲染质量等级。"),
        "particle_quality" => ("粒子质量", "粒子特效渲染质量等级。"),
        "reflection_quality" => ("反射质量", "环境反射渲染质量等级。"),
        "subsurface_scatter_quality" => ("次表面散射", "次表面散射质量 (皮肤等材质)。"),
        "tessellation" => ("曲面细分", "曲面细分等级。"),
        "texture_quality" => ("纹理质量", "纹理质量等级 (未发现读取处)。"),
        "volumetrics_quality" => ("体积效果质量", "体积光、体积雾等效果质量。"),
        "water_quality" => ("水面质量", "水面渲染质量等级。"),
        "async_compute_enabled" => ("异步计算", "允许游戏在异步计算队列上执行任务。"),
        "alpha_transmission" => ("半透明透光", "薄表面透光质量 (树叶、布料等)。"),
        "bvh_quality" => ("光追结构质量", "光线追踪加速结构 (BVH) 质量等级。"),
        "damage_models_enabled" => ("损毁模型", "车辆与物体的损毁变形模型开关。"),
        "decal_quality" => ("贴花质量", "弹孔、痕迹等贴花渲染质量。"),
        "decoration_resolution_shift" => ("装饰纹理降级", "装饰纹理分辨率的 2 次幂降级偏移。"),
        "deepsurface_quality" => ("深层表面质量", "可变形表面质量 (雪地、泥地、沙地)。"),
        "directional_screen_space_shadow_quality" => ("太阳屏幕空间阴影", "太阳光屏幕空间阴影质量。"),
        "fur_display_quality" => ("毛发显示质量", "毛发渲染质量等级。"),
        "grass_lod" => ("草地细节距离", "草地渲染细节的距离缩放系数。"),
        "hair_gpu_memory_budget" => ("头发显存预算", "显卡上分配给头发渲染的显存预算。"),
        "hair_simulation_quality" => ("头发物理质量", "头发物理模拟质量等级。"),
        "lod_scale" => ("物体细节距离", "物体 LOD 细节距离缩放系数。"),
        "tex_lod_scale_global" => ("纹理距离 (全局)", "全局纹理细节距离缩放系数。"),
        "tex_lod_scale_mat_high" => ("纹理距离 (高精材质)", "高精度材质的纹理细节距离缩放。"),
        "tex_lod_scale_mat_med" => ("纹理距离 (中精材质)", "中等精度材质的纹理细节距离缩放。"),
        "tex_lod_scale_mat_low" => ("纹理距离 (低精材质)", "低精度材质的纹理细节距离缩放。"),
        "tex_lod_scale_buildings" => ("纹理距离 (建筑)", "建筑物的纹理细节距离缩放。"),
        "tex_lod_scale_objects" => ("纹理距离 (物体)", "场景物体的纹理细节距离缩放。"),
        "tex_lod_scale_hd" => ("纹理距离 (高清模型)", "高清模型的纹理细节距离缩放。"),
        "tex_lod_scale_orphan_hd" => ("纹理距离 (独立高清)", "无父级高清模型的纹理细节距离缩放。"),
        "tex_lod_scale_lod" => ("纹理距离 (远景)", "远景模型的纹理细节距离缩放。"),
        "tex_lod_scale_slod1" => ("纹理距离 (极远 1)", "极远模型 1 级纹理细节距离缩放。"),
        "tex_lod_scale_slod2" => ("纹理距离 (极远 2)", "极远模型 2 级纹理细节距离缩放。"),
        "tex_lod_scale_slod3" => ("纹理距离 (极远 3)", "极远模型 3 级纹理细节距离缩放。"),
        "tex_lod_scale_slod4" => ("纹理距离 (极远 4)", "极远模型 4 级纹理细节距离缩放。"),
        "small_cull_threshold" => ("小物体剔除阈值", "低于此尺寸的小物体将不再绘制。"),
        "max_tex_upgrades_per_frame" => ("每帧纹理升级上限", "流式加载器每帧最多升级的纹理数量。"),
        "texture_streaming_quality" => ("纹理流式质量", "纹理流式加载系统的质量等级。"),
        "lens_flares_screen_res_div_exponent" => ("镜头光晕分辨率", "镜头光晕分辨率相对屏幕的 2 次幂缩放。"),
        "ped_max_texture_quality" => ("人物纹理上限", "行人/角色纹理最高清晰度等级。"),
        "ped_prop_max_texture_quality" => ("人物道具纹理上限", "角色配饰道具纹理最高清晰度等级。"),
        "pom_quality" => ("视差遮挡质量", "视差遮挡贴图 (POM) 质量等级。"),
        "rt_directional_shadows" => ("光追太阳阴影", "太阳光的光线追踪阴影质量。"),
        "rt_local_shadows" => ("光追局部阴影", "局部光源的光线追踪阴影质量。"),
        "rt_lod_light_shadows" => ("光追远景灯光", "远景灯光的光线追踪阴影开关。"),
        "rt_dynamic_shadows" => ("光追动态阴影", "移动物体的光线追踪阴影开关。"),
        "shadow_alpha_shadow_quality" => ("半透明阴影质量", "半透明表面的阴影渲染质量。"),
        "shadow_alpha_tinted_shadows" => ("半透明彩色阴影", "半透明表面的染色阴影开关。"),
        "shadow_grass_shadows" => ("草地阴影", "草地阴影渲染质量等级。"),
        "shadow_long_shadows" => ("长阴影", "低角度长阴影开关。"),
        "shadow_particle_shadows" => ("粒子阴影", "粒子投射阴影开关。"),
        "shadow_soft_shadows" => ("柔和阴影", "柔和阴影过滤质量等级。"),
        "sharpen_intensity" => ("高级锐化强度", "高级设置中的第二锐化强度 (未发现读取处)。"),
        "ssro_sample_count" => ("屏幕空间采样数", "屏幕空间反射与遮挡的采样数量。"),
        "transfer_queues_enabled" => ("传输队列", "允许游戏使用专用传输队列。"),
        "tree_quality" => ("树木质量", "树木渲染质量等级。"),
        "tree_tessellation_enabled" => ("树木曲面细分", "树木曲面细分开关。"),
        "imposter_quality" => ("远景替代体质量", "远景平面替代体 (Imposter) 渲染质量。"),
        "vehicle_lod_bias" => ("载具细节偏移", "载具模型细节距离偏移值。"),
        "vehicle_max_texture_quality" => ("载具纹理上限", "载具最高纹理清晰度等级。"),
        "vehicle_hd_count" => ("高清载具数量", "同时保持高清细节的载具数量上限。"),
        "volumetrics_lighting_quality" => ("体积光照质量", "体积光/雾的光照计算质量。"),
        "volumetrics_raymarch_resolution_unclamped" => ("体积全分辨率步进", "不限制体积光线步进的分辨率。"),
        "water_lighting_quality" => ("水面光照质量", "水面光照渲染质量等级。"),
        "water_reflection_res_x" => ("水面反射宽度", "水面反射贴图宽度 (像素)。"),
        "water_reflection_res_y" => ("水面反射高度", "水面反射贴图高度 (像素)。"),
        "water_reflection_ssr" => ("水面屏幕空间反射", "水面屏幕空间反射 (SSR) 开关。"),
        "water_simulation_quality" => ("水面模拟质量", "水面物理模拟质量等级。"),
        "water_surface_wave_sim_quality" => ("水波模拟质量", "水面波浪动态模拟质量等级。"),
        "water_tessellation_quality" => ("水面曲面细分", "水面曲面细分质量等级。"),
        "weapon_max_texture_quality" => ("武器纹理上限", "武器最高纹理清晰度等级。"),
        "world_height_shadow_quality" => ("高度图阴影质量", "世界高度图阴影质量等级。"),
        "map_msaa" => ("地图多重采样", "小地图/大地图多重采样抗锯齿开关。"),
        "vrs_enabled" => ("可变速率着色 (VRS)", "可变速率着色开关。"),
        "timecycle_quality" => ("昼夜循环质量", "时间与天气过渡效果质量等级。"),
        "manual_mip_bias" => ("手动纹理偏移", "手动纹理 Mipmap 偏移 (负值更锐利，正值更模糊)。"),
        _ => return None,
    })
}

/// Translates a M&K binding's `(label, about)` by its `ControlMeta::key`.
pub(super) fn binding(key: &str) -> Option<(&'static str, &'static str)> {
    Some(match key {
        "MoveUp" => ("前进 / 油门 (左摇杆上)", "步行前进；开启键盘驾驶时为载具油门。"),
        "MoveDown" => ("后退 / 刹车 (左摇杆下)", "步行后退；开启键盘驾驶时为载具刹车/倒车。"),
        "MoveLeft" => ("左移 / 左转", "左摇杆向左。"),
        "MoveRight" => ("右移 / 右转", "左摇杆向右。"),
        "Sprint" => ("自动冲刺 (可选)", "可选专用冲刺键 (受冲刺模式控制)。默认无，因为 A 键已绑定 Shift/Enter。"),
        "RT" => ("射击 / 右扳机 (RT)", "右扳机 (步行射击，飞行器加油门)。"),
        "LT" => ("瞄准 / 左扳机 (LT)", "左扳机 (步行瞄准，飞行器减油门)。"),
        "A" => ("冲刺 / 确认 (A)", "Xbox A 键：经典方案下为冲刺、加速游泳、菜单确认 (默认 Shift, Enter)。"),
        "B" => ("换弹 / 取消 (B)", "Xbox B 键：经典方案下为换弹、菜单返回/取消 (默认 R, Backspace)。"),
        "X" => ("跳跃 / 近战 (X)", "Xbox X 键：经典方案下为跳跃/攀爬、船只跳跃、自动驾驶、车内切换武器 (默认 Space, X)。"),
        "Y" => ("上车 / 下车 (Y)", "Xbox Y 键：进入或离开载具。"),
        "LB" => ("武器轮 / 装备 (LB)", "Xbox 左肩键 (LB)。"),
        "RB" => ("掩体 / 车内射击 (RB)", "Xbox 右肩键 (RB)。"),
        "LS" => ("蹲伏 / 喇叭 (LS)", "左摇杆按下：经典方案下为蹲伏、载具喇叭、飞机起落架 (默认 Ctrl)。"),
        "RS" => ("向后看 (RS)", "右摇杆按下 (RS)。"),
        "Focus" => ("专注 / 特殊能力 (LS+RS)", "一键同时按下 LS + RS。"),
        "Menu" => ("暂停 / 菜单 (Start)", "打开暂停菜单。"),
        "View" => ("视角 / 地图 (View)", "切换镜头距离或打开地图 (默认 V, M)。"),
        "DpadUp" => ("方向键上 (手机)", "方向键上 / 打开手机。"),
        "DpadDown" => ("方向键下 (快捷导航)", "方向键下 / 快捷导航。"),
        "DpadLeft" => ("方向键左 (载具菜单)", "方向键左 / 载具菜单。"),
        "DpadRight" => ("方向键右 / 交互", "方向键右 / 场景交互 / 搭档菜单。"),
        "Handbrake" => ("驾驶手刹 (A)", "开启键盘驾驶时的陆地载具手刹 (船只仍保留 Space 跳跃)。"),
        "AircraftYawLeft" => ("飞机左偏航 (X)", "开启键盘驾驶时的飞行器左偏航 (Q 为偏航时 Space 触发 RB)。"),
        "AircraftYawRight" => ("飞机右偏航 (B)", "开启键盘驾驶时的飞行器右偏航 (默认 E；按 Delete 清除)。"),
        "Headlights" => ("载具车灯 (原生)", "原生 PC 车灯开关，不会触发低头 (需开启原生 PC 动作)。"),
        "QuickThrow" => ("快速投掷 / 引爆", "瞄准时快速投掷与引爆炸药 (需开启原生 PC 动作)。"),
        "SwitchShoulder" => ("切换左右肩 (瞄准)", "步行瞄准时切换左右肩视角而不跳跃 (需开启原生 PC 动作)。"),
        "Dive" => ("潜水下潜 (原生)", "游泳时的原生 PC 下潜按键 (需开启原生 PC 动作)。"),
        "VehicleAim" => ("载具内瞄准", "车/船内直接瞄准射击而不刹车或打开武器轮 (需开启原生 PC 动作)。"),
        "RightStickMouse" => ("鼠标 -> 右摇杆", "按住后用鼠标模拟平滑 360 度右摇杆 (撬锁/接线/钓鱼)。"),
        "LookUp" => ("右摇杆上 (小游戏)", "键盘模拟右摇杆向上 (撬锁/接线小游戏)。"),
        "LookDown" => ("右摇杆下 (小游戏)", "键盘模拟右摇杆向下 (撬锁/接线小游戏)。"),
        "LookLeft" => ("右摇杆左 (小游戏)", "键盘模拟右摇杆向左 (撬锁/接线小游戏)。"),
        "LookRight" => ("右摇杆右 (小游戏)", "键盘模拟右摇杆向右 (撬锁/接线小游戏)。"),
        _ => return None,
    })
}

/// Translates common option choice values into concise Chinese.
pub(super) fn choice(text: &str) -> String {
    match text {
        "default" => "默认".to_owned(),
        "on" => "开".to_owned(),
        "off" => "关".to_owned(),
        "off (title's)" => "关 (游戏自带)".to_owned(),
        "borderless" => "无边框".to_owned(),
        "windowed" => "窗口化".to_owned(),
        "native" => "原生".to_owned(),
        "ultra quality" => "超高质量".to_owned(),
        "quality" => "质量".to_owned(),
        "balanced" => "平衡".to_owned(),
        "performance" => "性能".to_owned(),
        "ultra performance" => "超级性能".to_owned(),
        "boost" => "增强".to_owned(),
        "low" => "低".to_owned(),
        "medium" => "中".to_owned(),
        "high" => "高".to_owned(),
        "very high" => "极高".to_owned(),
        "ultra" => "极致".to_owned(),
        "auto" => "自动".to_owned(),
        "auto (1.5s)" => "自动 (1.5秒)".to_owned(),
        "keys" => "键鼠图标".to_owned(),
        "xbox" => "Xbox 图标".to_owned(),
        "playstation" => "PlayStation 图标".to_owned(),
        "press Enter" => "按 Enter 确认".to_owned(),
        "linear" => "线性".to_owned(),
        "quadratic" => "二次曲线".to_owned(),
        "Game default" => "游戏默认".to_owned(),
        "standard" => "标准".to_owned(),
        "natural" => "自然".to_owned(),
        "cinematic" => "电影感".to_owned(),
        other => match other.strip_suffix(" deg") {
            Some(degrees) => format!("{degrees}°"),
            None => other.to_owned(),
        },
    }
}

/// The redesigned menu's own words ([`super::menu`]), by their English.
pub(super) fn ui(en: &str) -> Option<&'static str> {
    Some(match en {
        // Tabs.
        "Graphics" => "画面",
        "Display" => "显示",
        "Controls" => "控制",
        "Key bindings" => "按键绑定",
        "Advanced" => "高级",
        // Groups.
        "Image quality" => "画质",
        "Smoothness and response" => "流畅度与响应",
        "Detail" => "细节",
        "Effects" => "特效",
        "Experimental" => "实验性",
        "More" => "更多",
        "Screen" => "屏幕",
        "Brightness and HDR" => "亮度与 HDR",
        "Camera" => "镜头",
        "Overlays" => "浮层",
        "Controller" => "手柄",
        "Mouse" => "鼠标",
        "Keyboard" => "键盘",
        "Driving" => "驾驶",
        "On foot" => "步行",
        "Combat" => "战斗",
        "Vehicles" => "载具",
        "Aircraft" => "飞行器",
        "Phone and menus" => "手机与菜单",
        "Minigames" => "小游戏",
        "Layouts and defaults" => "键位预设与默认",
        "Rendering" => "渲染",
        "Engine overrides" => "引擎覆盖",
        "Console settings that were never tested on PC. Some do nothing, and some can break the picture." => {
            "游戏内部读取的主机设置，在 PC 上的效果尚未验证。有些无效，有些可能破坏画面。"
        }
        "Shadows and ray tracing" => "阴影与光线追踪",
        "Lighting and fog" => "光照与雾",
        "Water and reflections" => "水面与反射",
        "Textures and distance" => "纹理与距离",
        "World, vehicles and people" => "世界、载具与人物",
        // Hints and facts.
        "Cancel" => "取消",
        "Clear" => "清除",
        "Hide" => "隐藏",
        "Move" => "移动",
        "Change" => "修改",
        "Next tab" => "下一页",
        "Game" => "游戏",
        "Environment" => "环境变量",
        "Next start" => "下次启动",
        "Now" => "立即生效",
        "Now, the picture resets once" => "立即生效 (画面重置一次)",
        "Now, saved to bindings.ini" => "立即生效，保存到 bindings.ini",
        "Applies" => "生效",
        "Default" => "默认",
        "Press again to reset" => "再按一次以重置",
        "Press a key" => "请按键",
        "Apply" => "应用",
        "Reset" => "重置",
        "File:" => "文件:",
        "This run:" => "本次运行值:",
        "No hooks for this build: the title's settings are not changed." => "当前游戏版本无设置钩子：无法修改游戏内设置。",
        "Press any keyboard key or Mouse1..Mouse5 to bind. Esc cancels; Delete clears." => {
            "按任意键盘按键或鼠标1..5键进行绑定。Esc 取消；Delete 清除绑定。"
        }
        // Statuses.
        "Rebind cancelled." => "已取消改键。",
        "Bound to" => "已绑定到",
        "Binding cleared." => "已清除绑定。",
        "Reset all controls to defaults." => "已恢复全部默认控制设置。",
        "Layout preset applied." => "已应用键位预设。",
        "Mouse & Keyboard inactive (check Enabled=1 or bindings.ini syntax)." => {
            "键鼠控制未启用 (请检查 Enabled=1 或 bindings.ini 语法)。"
        }
        "Could not save bindings.ini." => "保存 bindings.ini 失败。",
        "Could not save settings.ini. Check file access and try again." => "保存 settings.ini 失败，请检查文件权限后重试。",
        ", from the next start" => "，下次启动生效",
        // The panel's own words (`larp_overlay::settings::Labels`).
        "Close" => "关闭",
        "VRAM in use" => "显存占用",
        "Reset to default" => "恢复默认",
        _ => return None,
    })
}
