//! ZvkVI: Brazilian Portuguese for the in-game F10 settings menu (and,
//! through [`larp_overlay::lang`], F9 and the notices).
//!
//! On by the same rule as the Chinese ([`super::zh`]), for a tag that
//! starts with `pt`:
//! 1. `LARP_OVERLAY_LANG` (the launcher's F10 language, or its own language),
//! 2. else `LARP_GAME_LANGUAGE`,
//! 3. else the Windows user's locale.

use std::sync::OnceLock;

fn is_pt_tag(tag: &str) -> bool {
    let t = tag.trim();
    t.len() >= 2 && t[..2].eq_ignore_ascii_case("pt")
}

/// Returns `true` when the F10 menu should be displayed in Portuguese.
pub(super) fn enabled() -> bool {
    static PT: OnceLock<bool> = OnceLock::new();
    *PT.get_or_init(|| {
        if super::zh::enabled() {
            return false;
        }
        if let Ok(val) = std::env::var("LARP_OVERLAY_LANG") {
            let trimmed = val.trim();
            if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("auto") {
                return is_pt_tag(trimmed);
            }
        }
        if let Some(locale) = crate::modules::kernel::game_language_override() {
            return is_pt_tag(locale);
        }
        #[cfg(windows)]
        {
            let mut buf = [0u16; 85];
            let len = crate::modules::kernel::GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32);
            if len > 1 {
                let locale = String::from_utf16_lossy(&buf[..(len as usize - 1)]);
                return is_pt_tag(&locale);
            }
        }
        false
    })
}

/// Translates a setting's `(label, about)` by its key.
pub(super) fn setting(key: &str) -> Option<(&'static str, &'static str)> {
    Some(match key {
        // Picture page
        "resolution" => ("Resolução", "O jogo define isto uma vez ao iniciar. Mude no launcher antes de jogar."),
        "display_mode" => ("Modo de tela", "Alt+Enter alterna entre eles durante o jogo."),
        "hdr" => (
            "HDR10",
            "Saída HDR10 (BT.2020 PQ). Precisa do HDR do Windows ligado no monitor; se não, volta para SDR sem problemas.",
        ),
        "hdr_peak_brightness" => (
            "Brilho máximo do HDR",
            "Brilho dos pontos mais claros no HDR, em nits. Use o brilho máximo do seu monitor. O padrão do jogo é 1000.",
        ),
        "hdr_black_level" => (
            "Nível de preto do HDR",
            "O quanto as sombras escurecem no HDR. Menor deixa o preto mais profundo. O padrão do jogo é 50.",
        ),
        "hdr_brightness" => (
            "Brilho do HDR",
            "Brilho geral da imagem no HDR. Os pontos claros ficam abaixo do brilho máximo. O padrão do jogo é 50.",
        ),
        "hdr_paper_white" => (
            "Brilho do HUD no HDR",
            "Brilho do HUD, dos menus do jogo e dos overlays F9 e F10 no HDR, em nits. O padrão é 150.",
        ),
        "frame_rate" => (
            "Limite de FPS",
            "Um limite menor e estável pode parecer mais fluido que um FPS maior que fica oscilando.",
        ),
        "upscaler" => (
            "Upscaler",
            "O que aumenta a imagem: NVIDIA DLSS ou AMD FSR (FSR 4 nas placas AMD que têm, senão FSR 3.1), no lugar do upscaler do próprio jogo, que renderiza em dois terços da saída (desligado).",
        ),
        "upscaler_mode" => (
            "Modo do upscaler",
            "Tamanho de renderização com DLSS ou FSR, em cada lado como parte da saída: nativo 1.0 (só Series X, usa mais VRAM), ultra qualidade 0.77, qualidade 0.667, equilibrado 0.58, desempenho 0.5, ultra desempenho 0.333.",
        ),
        "upscaler_sharpening" => (
            "Nitidez do upscaler",
            "Nitidez da imagem aumentada (desligado até 1.0) com DLSS, XeSS e FSR (o RCAS do próprio FSR, a não ser que escolha NIS); nenhuma com o upscaler do jogo.",
        ),
        "upscaler_sharpener" => (
            "Filtro de nitidez",
            "RCAS (padrão) ou NIS com DLSS, XeSS e FSR; CAS só com DLSS e XeSS (o FSR fica com o próprio RCAS). Muda na hora.",
        ),
        "fsr_version" => (
            "Versão do FSR",
            "Qual AMD FSR roda com o FSR ligado: FSR 4 ou FSR 3.1. Por padrão FSR 4 nas placas RX 9000 (RDNA 4), senão FSR 3.1.",
        ),
        "neural_rendering" => (
            "Renderização neural (DLSS 5)",
            "Experimental. Roda a rede neural do DLSS 5 depois do FSR ou do XeSS. Placas RX 7000 e RX 9000. Precisa de um modelo feito do seu próprio nvngx_dlssnr.dll.",
        ),
        "neural_rendering_scale" => (
            "Resolução da renderização neural",
            "A resolução em que a rede roda. Valores menores aliviam a GPU e perdem detalhe fino. A resolução da tela não muda.",
        ),
        "neural_reuse" => (
            "Reaproveitamento de quadros neurais",
            "Quadros refeitos depois de cada um que passa pela rede. Mais FPS em troca de memória da placa; movimento rápido fica pior e o tempo de quadro menos regular.",
        ),
        "neural_style" => (
            "Estilo da renderização neural",
            "O visual da rede: Padrão, Natural (cores mais suaves) ou Cinematográfico (cores de filme). Muda na hora.",
        ),
        "neural_intensity" => (
            "Intensidade da renderização neural",
            "A força da melhoria da rede: 0 nada, 1 a da própria rede, 2 duas vezes mais forte.",
        ),
        "neural_local_structure" => (
            "Estrutura local neural",
            "Detalhe fino de superfície que a rede adiciona: menor é mais suave, maior é mais detalhado.",
        ),
        "neural_local_tone" => (
            "Tom local neural",
            "Contraste e luz locais que a rede adiciona: menor é mais chapado, maior tem mais contraste.",
        ),
        "neural_auto_mask" => (
            "Máscara de pele neural",
            "Encontra a pele e a trata à parte, para os rostos manterem a própria estrutura (veja a estrutura da pele).",
        ),
        "neural_skin_structure" => (
            "Estrutura da pele neural",
            "Estrutura na pele, com a máscara de pele ligada: -1 igual ao resto da imagem, 0 suave, 1 o máximo de detalhe.",
        ),
        "ray_reconstruction" => (
            "Ray Reconstruction",
            "Usa o DLSS para limpar o ruído dos reflexos e sombras com ray tracing. Usa mais VRAM.",
        ),
        "frame_generation" => (
            "Geração de quadros",
            "Quadros gerados entre os do jogo: um, dois ou três para cada (2x a 4x; FSR é 2x; XeSS é 2x a 4x e muda na hora, com 6x experimental). Precisa do upscaling DLSS, FSR ou XeSS.",
        ),
        "frame_generator" => (
            "Gerador de quadros",
            "O que gera os quadros extras: NVIDIA DLSS (RTX 40/50 ou MFG-Unlocker), AMD FSR (2x em qualquer placa) ou Intel XeSS (2x a 4x em NVIDIA/AMD, 6x experimental). A troca vale na hora, com uma pausa curta.",
        ),
        "hud_outside_generation" => (
            "HUD fora do gerador",
            "Ligado: só o jogo é gerado; mapa, ícones e textos ficam nítidos, sem rastro, e andam no ritmo dos quadros reais. Desligado: o HUD é gerado junto; anda mais liso, mas pode borrar e entortar. Vale na hora, no XeSS; FSR e DLSS já deixam o HUD de fora.",
        ),
        "reflex" => (
            "NVIDIA Reflex",
            "O driver começa cada ciclo do jogo o mais tarde que a placa aguenta, então o controle responde antes. Boost também segura a placa no clock máximo. Placas NVIDIA.",
        ),
        "anti_lag" => (
            "AMD Anti-Lag 2",
            "O driver Radeon começa cada ciclo do jogo o mais tarde que a placa aguenta entregar o quadro, então os comandos aparecem antes. Radeon, Adrenalin 24 ou mais novo.",
        ),
        "frame_warp" => (
            "Reflex 2 Frame Warp (experimental)",
            "NVIDIA Reflex 2 Frame Warp experimental (precisa do nvngx_latewarp.dll em dlss/ ou streamline/). Ajusta cada quadro 3D para a sua mira mais recente logo antes de exibir, sem mexer no HUD. Melhor em primeira pessoa com FPS alto e sem geração de quadros. Desligado por padrão.",
        ),
        "frame_warp_reach" => (
            "Alcance do Frame Warp",
            "Quantos graus o Frame Warp pode virar um quadro (menos em terceira pessoa, veículos e FPS baixo). Acima de 1.9 as bordas borram mais.",
        ),
        "texture_detail" => (
            "Qualidade das texturas",
            "Baixe isto primeiro se faltar VRAM. Cada passo para baixo corta pela metade a resolução das texturas carregadas.",
        ),
        "anisotropic_filtering" => (
            "Filtragem anisotrópica",
            "Deixa ruas, chão e paredes nítidos quando vistos de lado. O jogo mistura 2x a 8x; 16x é o mais nítido. Depois de mudar, a próxima abertura demora mais.",
        ),
        "depth_of_field" => (
            "Profundidade de campo",
            "Experimental. Desligado: sem o desfoque de profundidade, tudo fica em foco.",
        ),
        "rain_fix" => (
            "Correção da chuva (F10)",
            "Padrão segue o launcher. Ligado ou Desligado substitui na hora. Missões e cenas mantêm a própria chuva.",
        ),
        "swap_face_buttons" => (
            "Trocar A/B e X/Y",
            "Usa os rótulos de controle da Nintendo no jogo e neste menu. As teclas do teclado não mudam.",
        ),
        "first_person" => (
            "Primeira pessoa",
            "Muda para a visão do personagem a pé e dirigindo. F7 ou o atalho de primeira pessoa do menu de câmera também alternam. Só na versão 1.0.2.1 do jogo.",
        ),
        "first_person_fov" => ("Campo de visão em primeira pessoa", "Campo de visão horizontal base em 16:9. O zoom continua funcionando."),
        "vignette" => (
            "Vinheta",
            "Experimental. Desligado: os cantos da imagem não escurecem (a passada final fica um pouco mais lenta).",
        ),
        "aim_vignette" => (
            "Vinheta de mira e velocidade",
            "Experimental, só na versão 1.0.2.1. Desligado: sem vinheta escura ao mirar ou andar rápido; a exposição também não muda.",
        ),
        "dark_edges" => (
            "Bordas escuras da tela",
            "Experimental, parcial: se aparecerem blocos quadrados, ligue de novo. Desligado: o topo, a base e os lados não escurecem.",
        ),
        "heat_haze" => (
            "Distorção do calor",
            "Experimental. Desligado: pula a distorção de calor e mantém o céu e a atmosfera.",
        ),
        "draw_scale" => (
            "Distância de desenho",
            "Até onde objetos e grama mantêm o detalhe. Abaixo de 100%, o jogo também esconde mais objetos pequenos.",
        ),
        "crowd_density" => ("Densidade de pedestres", "Menos pedestres aliviam o processador em áreas cheias."),
        "traffic_density" => ("Densidade do trânsito", "Menos veículos andando e estacionados aliviam o processador em áreas cheias."),
        "panel_scale" => ("Tamanho do overlay de desempenho", "Tamanho do overlay F9. Tamanhos grandes encolhem para caber na tela."),
        "panel_position" => ("Posição do overlay de desempenho", "Em qual canto da tela o F9 aparece."),
        "menu_scale" => ("Tamanho do menu de configurações", "Muda o tamanho do menu F10 e do texto. O menu fica centralizado."),
        "overlay_opacity" => (
            "Opacidade do overlay",
            "Valores menores mostram mais do jogo atrás do F9, do F10 e dos avisos. O texto continua sólido.",
        ),
        "perf_alerts" => (
            "Alertas de desempenho",
            "Automático avisa quando a VRAM, a memória ou a compilação de shaders derrubam o FPS. Sempre mostra no topo da tela o que está segurando o FPS. F11 dispensa.",
        ),
        "scaling_mode" => (
            "Escala de renderização (do jogo)",
            "O tamanho de renderização do próprio jogo como parte da saída; com DLSS ou FSR vale o tamanho deles.",
        ),
        "taa" => ("Anti-aliasing temporal", "Suaviza bordas serrilhadas misturando vários quadros. Use 0 para desligar."),
        "motion_blur" => ("Desfoque de movimento", "Desfoca movimentos rápidos."),
        "motion_blur_limit" => ("Limite do desfoque de movimento", "O rastro mais longo que o desfoque pode fazer."),
        "motion_blur_scale" => ("Força do desfoque de movimento", "O quanto o desfoque é forte."),
        "gamma" => ("Gama", "Valores maiores deixam a imagem mais escura."),
        "sync_interval" => (
            "Intervalo de sincronia",
            "Quantas atualizações da tela cada quadro dura. Só define o FPS quando o limite do jogo é zero.",
        ),
        "left_stick_sensitivity" => (
            "Sensibilidade do analógico esquerdo",
            "Só controle. Abaixo de 100%, empurrar até o fim reduz o movimento e a direção.",
        ),
        "left_stick_curve" => ("Curva do analógico esquerdo", "Só controle. Quadrática suaviza movimentos pequenos e mantém o empurrão total."),
        "right_stick_sensitivity" => (
            "Sensibilidade do analógico direito",
            "Só controle. Abaixo de 100%, empurrar até o fim gira a câmera mais devagar.",
        ),
        "right_stick_curve" => ("Curva do analógico direito", "Só controle. Quadrática suaviza movimentos pequenos e mantém o empurrão total."),

        // Untested page
        "desired_fps" => ("FPS desejado", "Nenhuma parte do jogo lê esta segunda opção de FPS, até onde se sabe."),
        "directional_shadow_quality" => ("Sombras do sol", "Qualidade das sombras do sol."),
        "global_illumination_quality" => ("Iluminação global", "Qualidade da luz que rebate nas superfícies."),
        "graphics_quality_preset" => ("Predefinição gráfica do motor", "Nenhuma parte do jogo lê este número de predefinição, até onde se sabe."),
        "lighting_quality" => ("Iluminação", "Qualidade da iluminação da cena."),
        "local_shadow_quality" => ("Sombras de luzes próximas", "Qualidade das sombras de luzes próximas."),
        "mirror_quality" => ("Espelhos", "Qualidade dos reflexos nos espelhos."),
        "particle_quality" => ("Partículas", "Qualidade de partículas como fumaça, faíscas e poeira."),
        "reflection_quality" => ("Reflexos", "Qualidade dos reflexos."),
        "subsurface_scatter_quality" => ("Luz sob a pele", "Qualidade da luz espalhada logo abaixo de superfícies como a pele."),
        "tessellation" => ("Detalhe de superfície", "O quanto o jogo divide as superfícies em formas menores."),
        "texture_quality" => ("Qualidade de textura do motor", "Nenhuma parte do jogo lê esta opção de textura, até onde se sabe."),
        "volumetrics_quality" => ("Névoa e feixes de luz", "Qualidade de efeitos como névoa e feixes de luz."),
        "water_quality" => ("Água", "Qualidade da água na cena."),
        "async_compute_enabled" => ("Computação assíncrona", "Deixa o jogo mandar cálculos para uma fila separada da GPU."),
        "alpha_transmission" => ("Luz em superfícies finas", "Qualidade da luz que passa por folhas, tecidos e outras superfícies finas."),
        "bvh_quality" => ("Detalhe do ray tracing", "Qualidade das estruturas que o jogo usa para traçar raios na cena."),
        "damage_models_enabled" => ("Modelos de dano", "Mostra o dano em veículos e objetos."),
        "decal_quality" => ("Decalques", "Qualidade das marcas aplicadas nas superfícies."),
        "decoration_resolution_shift" => ("Resolução das texturas de decoração", "Resolução das texturas de decoração como fração do tamanho cheio."),
        "deepsurface_quality" => ("Neve, lama e areia", "Qualidade das superfícies que mudam de forma, como neve, lama e areia."),
        "directional_screen_space_shadow_quality" => ("Sombras do sol na tela", "Qualidade das sombras do sol calculadas pelo que está visível na tela."),
        "fur_display_quality" => ("Pelos", "Qualidade dos pelos que o jogo desenha."),
        "grass_lod" => ("Distância da grama", "Até onde a grama mantém o detalhe."),
        "hair_gpu_memory_budget" => ("Memória para cabelos", "Quanta memória da GPU o jogo reserva para os cabelos."),
        "hair_simulation_quality" => ("Movimento dos cabelos", "Qualidade da simulação dos cabelos."),
        "lod_scale" => ("Distância dos objetos", "Até onde os objetos mantêm o detalhe."),
        "tex_lod_scale_global" => ("Distância das texturas", "Até onde as texturas mantêm o detalhe."),
        "tex_lod_scale_mat_high" => ("Distância de materiais detalhados", "Até onde as texturas de materiais muito detalhados mantêm o detalhe."),
        "tex_lod_scale_mat_med" => ("Distância de materiais médios", "Até onde as texturas de materiais de detalhe médio mantêm o detalhe."),
        "tex_lod_scale_mat_low" => ("Distância de materiais simples", "Até onde as texturas de materiais pouco detalhados mantêm o detalhe."),
        "tex_lod_scale_buildings" => ("Distância das texturas de prédios", "Até onde as texturas dos prédios mantêm o detalhe."),
        "tex_lod_scale_objects" => ("Distância das texturas de objetos", "Até onde as texturas dos objetos mantêm o detalhe."),
        "tex_lod_scale_hd" => ("Distância das texturas de modelos HD", "Até onde as texturas dos modelos muito detalhados mantêm o detalhe."),
        "tex_lod_scale_orphan_hd" => ("Distância de modelos HD avulsos", "Até onde as texturas mantêm o detalhe em modelos HD sem modelo pai."),
        "tex_lod_scale_lod" => ("Texturas de modelos distantes", "Até onde as texturas dos modelos distantes mantêm o detalhe."),
        "tex_lod_scale_slod1" => ("Texturas de modelos longe, nível 1", "Até onde as texturas mantêm o detalhe no primeiro nível de modelos longe."),
        "tex_lod_scale_slod2" => ("Texturas de modelos longe, nível 2", "Até onde as texturas mantêm o detalhe no segundo nível de modelos longe."),
        "tex_lod_scale_slod3" => ("Texturas de modelos longe, nível 3", "Até onde as texturas mantêm o detalhe no terceiro nível de modelos longe."),
        "tex_lod_scale_slod4" => ("Texturas de modelos longe, nível 4", "Até onde as texturas mantêm o detalhe no quarto nível de modelos longe."),
        "small_cull_threshold" => ("Corte de objetos pequenos", "Objetos menores que isto somem; valores menores mantêm mais objetos visíveis."),
        "max_tex_upgrades_per_frame" => ("Melhorias de textura por quadro", "Quantas texturas podem subir de detalhe num quadro."),
        "texture_streaming_quality" => ("Carregamento de texturas", "Qualidade do carregamento de texturas enquanto você anda pelo mundo."),
        "lens_flares_screen_res_div_exponent" => ("Resolução do reflexo de lente", "Resolução dos reflexos de lente como fração do tamanho da tela."),
        "ped_max_texture_quality" => ("Limite de textura das pessoas", "A maior qualidade de textura permitida para pessoas."),
        "ped_prop_max_texture_quality" => ("Limite de textura dos acessórios", "A maior qualidade de textura permitida para os acessórios das pessoas."),
        "pom_quality" => ("Profundidade de superfície", "Qualidade do efeito de profundidade que deixa texturas planas com relevo."),
        "rt_directional_shadows" => ("Sombras do sol com ray tracing", "Qualidade das sombras do sol com ray tracing."),
        "rt_local_shadows" => ("Sombras locais com ray tracing", "Qualidade das sombras de luzes próximas com ray tracing."),
        "rt_lod_light_shadows" => ("Luzes distantes com ray tracing", "Usa ray tracing nas sombras de luzes distantes."),
        "rt_dynamic_shadows" => ("Sombras em movimento com ray tracing", "Usa ray tracing nas sombras de objetos em movimento."),
        "shadow_alpha_shadow_quality" => ("Sombras transparentes", "Qualidade das sombras de superfícies transparentes."),
        "shadow_alpha_tinted_shadows" => ("Sombras coloridas", "Deixa superfícies transparentes colorirem as próprias sombras."),
        "shadow_grass_shadows" => ("Sombras da grama", "Qualidade das sombras da grama."),
        "shadow_long_shadows" => ("Sombras longas", "Deixa os objetos fazerem sombras longas."),
        "shadow_particle_shadows" => ("Sombras de partículas", "Deixa as partículas fazerem sombra."),
        "shadow_soft_shadows" => ("Sombras suaves", "Qualidade das bordas suaves das sombras."),
        "sharpen_intensity" => ("Nitidez do motor", "Nenhuma parte do jogo lê esta força de nitidez extra, até onde se sabe."),
        "ssro_sample_count" => ("Amostras de reflexo e sombreamento", "Quantas amostras da tela o jogo usa para reflexos e sombreamento onde a luz é bloqueada."),
        "transfer_queues_enabled" => ("Filas de transferência", "Deixa o jogo usar filas separadas para transferir dados."),
        "tree_quality" => ("Árvores", "Qualidade das árvores na cena."),
        "tree_tessellation_enabled" => ("Geometria extra das árvores", "Divide as superfícies das árvores em formas menores para mais detalhe."),
        "imposter_quality" => ("Substitutos distantes", "Qualidade das imagens planas que substituem objetos distantes."),
        "vehicle_lod_bias" => ("Ajuste de detalhe dos veículos", "Ajusta o nível de detalhe que o jogo escolhe para os veículos."),
        "vehicle_max_texture_quality" => ("Limite de textura dos veículos", "A maior qualidade de textura permitida para veículos."),
        "vehicle_hd_count" => ("Veículos em alto detalhe", "Quantos veículos podem aparecer em alto detalhe ao mesmo tempo."),
        "volumetrics_lighting_quality" => ("Iluminação da névoa", "Qualidade da iluminação na névoa e em outros efeitos no ar."),
        "volumetrics_raymarch_resolution_unclamped" => ("Névoa sem limite de resolução", "Tira o limite de resolução ao traçar a luz pela névoa e efeitos parecidos."),
        "water_lighting_quality" => ("Iluminação da água", "Qualidade da iluminação na água."),
        "water_reflection_res_x" => ("Largura do reflexo na água", "Largura do reflexo na água, em pixels."),
        "water_reflection_res_y" => ("Altura do reflexo na água", "Altura do reflexo na água, em pixels."),
        "water_reflection_ssr" => ("Reflexos de tela na água", "Usa o que está visível na tela para desenhar reflexos na água."),
        "water_simulation_quality" => ("Movimento da água", "Qualidade da simulação da água."),
        "water_surface_wave_sim_quality" => ("Ondas da superfície", "Qualidade das ondas na superfície da água."),
        "water_tessellation_quality" => ("Detalhe da superfície da água", "O quanto o jogo divide a superfície da água em formas."),
        "weapon_max_texture_quality" => ("Limite de textura das armas", "A maior qualidade de textura permitida para armas."),
        "world_height_shadow_quality" => ("Sombras do terreno", "Qualidade das sombras calculadas pela altura do terreno."),
        "map_msaa" => ("Bordas suaves no mapa", "Usa várias amostras por pixel para suavizar as bordas no mapa."),
        "vrs_enabled" => ("Sombreamento de taxa variável", "Deixa a GPU sombrear partes da imagem com níveis de detalhe diferentes."),
        "timecycle_quality" => ("Hora do dia", "Qualidade da iluminação e de outros efeitos que mudam com a hora do dia."),
        "manual_mip_bias" => ("Ajuste de detalhe das texturas", "Valores negativos deixam as texturas mais nítidas e positivos mais suaves."),
        _ => return None,
    })
}

/// Translates a M&K binding's `(label, about)` by its `ControlMeta::key`.
pub(super) fn binding(key: &str) -> Option<(&'static str, &'static str)> {
    Some(match key {
        "MoveUp" => ("Frente / acelerar (analógico esq. cima)", "Anda para frente; com direção pelo teclado ligada, acelera o veículo."),
        "MoveDown" => ("Trás / frear (analógico esq. baixo)", "Anda para trás; com direção pelo teclado ligada, freia ou dá ré."),
        "MoveLeft" => ("Esquerda / virar à esquerda", "Analógico esquerdo para a esquerda."),
        "MoveRight" => ("Direita / virar à direita", "Analógico esquerdo para a direita."),
        "Sprint" => ("Correr automático (opcional)", "Tecla própria de corrida, opcional (segue o modo de corrida). Nenhuma por padrão, porque o A já está no Shift/Enter."),
        "RT" => ("Atirar / gatilho direito (RT)", "Gatilho direito (atira a pé, acelera aeronaves)."),
        "LT" => ("Mirar / gatilho esquerdo (LT)", "Gatilho esquerdo (mira a pé, desacelera aeronaves)."),
        "A" => ("Correr / confirmar (A)", "Botão A do Xbox: no esquema clássico corre, nada mais rápido e confirma nos menus (padrão Shift, Enter)."),
        "B" => ("Recarregar / cancelar (B)", "Botão B do Xbox: no esquema clássico recarrega e volta ou cancela nos menus (padrão R, Backspace)."),
        "X" => ("Pular / corpo a corpo (X)", "Botão X do Xbox: no esquema clássico pula ou escala, pula com o barco, liga o piloto automático e troca de arma no carro (padrão Espaço, X)."),
        "Y" => ("Entrar / sair do veículo (Y)", "Botão Y do Xbox: entra ou sai de um veículo."),
        "LB" => ("Roda de armas / equipamento (LB)", "Botão de ombro esquerdo do Xbox (LB)."),
        "RB" => ("Cobertura / atirar do veículo (RB)", "Botão de ombro direito do Xbox (RB)."),
        "LS" => ("Agachar / buzina (LS)", "Clique do analógico esquerdo: no esquema clássico agacha, buzina e recolhe o trem de pouso (padrão Ctrl)."),
        "RS" => ("Olhar para trás (RS)", "Clique do analógico direito (RS)."),
        "Focus" => ("Foco / habilidade especial (LS+RS)", "Aperta LS + RS juntos com uma tecla."),
        "Menu" => ("Pausa / menu (Start)", "Abre o menu de pausa."),
        "View" => ("Câmera / mapa (View)", "Muda a distância da câmera ou abre o mapa (padrão V, M)."),
        "DpadUp" => ("Direcional cima (celular)", "Direcional para cima / abre o celular."),
        "DpadDown" => ("Direcional baixo (navegação rápida)", "Direcional para baixo / navegação rápida."),
        "DpadLeft" => ("Direcional esquerda (menu do veículo)", "Direcional para a esquerda / menu do veículo."),
        "DpadRight" => ("Direcional direita / interagir", "Direcional para a direita / interagir / menu do parceiro."),
        "Handbrake" => ("Freio de mão (A)", "Freio de mão dos veículos de terra com direção pelo teclado ligada (o barco ainda pula com Espaço)."),
        "AircraftYawLeft" => ("Aeronave: guinada à esquerda (X)", "Guinada à esquerda da aeronave com direção pelo teclado ligada (com Q na guinada, Espaço aciona o RB)."),
        "AircraftYawRight" => ("Aeronave: guinada à direita (B)", "Guinada à direita da aeronave com direção pelo teclado ligada (padrão E; Delete limpa)."),
        "Headlights" => ("Faróis do veículo (nativo)", "Liga e desliga os faróis como no PC, sem abaixar a cabeça (precisa das ações nativas do PC)."),
        "QuickThrow" => ("Arremesso rápido / detonar", "Arremessa e detona explosivos rápido enquanto mira (precisa das ações nativas do PC)."),
        "SwitchShoulder" => ("Trocar o ombro (mira)", "Troca o ombro da câmera ao mirar a pé, sem pular (precisa das ações nativas do PC)."),
        "Dive" => ("Mergulhar (nativo)", "Tecla de mergulho do PC ao nadar (precisa das ações nativas do PC)."),
        "VehicleAim" => ("Mirar no veículo", "Mira e atira de dentro do carro ou barco sem frear nem abrir a roda de armas (precisa das ações nativas do PC)."),
        "RightStickMouse" => ("Mouse -> analógico direito", "Segure para o mouse imitar o analógico direito em 360 graus (fechaduras, ligação direta, pesca)."),
        "LookUp" => ("Analógico direito cima (minijogos)", "O teclado imita o analógico direito para cima (minijogos de fechadura e ligação direta)."),
        "LookDown" => ("Analógico direito baixo (minijogos)", "O teclado imita o analógico direito para baixo (minijogos de fechadura e ligação direta)."),
        "LookLeft" => ("Analógico direito esquerda (minijogos)", "O teclado imita o analógico direito para a esquerda (minijogos de fechadura e ligação direta)."),
        "LookRight" => ("Analógico direito direita (minijogos)", "O teclado imita o analógico direito para a direita (minijogos de fechadura e ligação direta)."),
        _ => return None,
    })
}

/// The controls page's own rows (presets and reset), by their English.
pub(super) fn control(label: &str) -> Option<(&'static str, &'static str)> {
    Some(match label {
        "Preset: Standard" => (
            "Predefinição: Padrão",
            "Atualiza A/B/X/LS/View/Corrida para o esquema Padrão (mantém a sensibilidade e o resto).",
        ),
        "Preset: Classic" => (
            "Predefinição: Clássico",
            "Atualiza A/B/X/LS/View/Corrida para o esquema Clássico (mantém a sensibilidade e o resto).",
        ),
        "Aim sensitivity" => (
            "Sensibilidade da mira",
            "Sensibilidade 1:1 nativa do mouse (rad/contagem). Atalhos: [ / ] ajustam na hora.",
        ),
        "Stick sensitivity" => (
            "Sensibilidade do analógico simulado",
            "Velocidade do mouse como analógico direito (na roda de armas e no Alt RightStickMouse).",
        ),
        "Invert Y" => ("Inverter Y", "Inverte a mira vertical 1:1 do mouse."),
        "Sprint mode" => (
            "Modo de corrida",
            "Corrida automática opcional: tap (toca o A sozinho), holda (segura o A), click/hold (LS no esquema Padrão).",
        ),
        "Keyboard driving" => (
            "Direção pelo teclado",
            "W/S acelera e freia, Shift/Ctrl inclina, Espaço é o freio de mão (o barco pula), Q/E guinada da aeronave. F5 alterna.",
        ),
        "Vehicle auto-center" => (
            "Câmera do veículo centraliza sozinha",
            "Câmera que segue o veículo: automático (1,5 s depois de mexer o mouse), desligado (nunca) ou ligado (original). F8 alterna na hora.",
        ),
        "Native PC actions" => (
            "Ações nativas do PC",
            "Controles nativos do jogo: troca de arma na rodinha, H faróis, G arremesso rápido, X ombro, Ctrl mergulho, botão direito mira no carro.",
        ),
        "Wheel weapon switch" => (
            "Trocar arma na rodinha",
            "A rodinha do mouse troca de arma a pé e de item na roda de armas (o zoom do mapa e os menus não mudam).",
        ),
        "Button prompts" => (
            "Ícones dos botões",
            "Estilo dos ícones na tela: automático (teclas do PC com o bindings.ini), teclado, Xbox ou PlayStation.",
        ),
        "Key binding" => ("Tecla", "Esta ação não está disponível."),
        "Reset all controls to defaults" => (
            "Restaurar todos os controles",
            "Volta toda sensibilidade, opção e tecla do bindings.ini para o padrão.",
        ),
        _ => return None,
    })
}

/// A choice as the menu shows it in English ([`super::menu::catalog::choice`]).
pub(super) fn shown(en: &str) -> Option<&'static str> {
    Some(match en {
        "Top left" => "Superior esquerdo",
        "Top right" => "Superior direito",
        "Bottom left" => "Inferior esquerdo",
        "Bottom right" => "Inferior direito",
        "Half" => "Metade",
        "Quarter" => "Um quarto",
        "Full" => "Cheia",
        "Off" => "Desligado",
        "On" => "Ligado",
        "Boost" => "Boost",
        "Standard" => "Padrão",
        "Natural" => "Natural",
        "Cinematic" => "Cinematográfico",
        "Native" => "Nativo",
        "Ultra quality" => "Ultra qualidade",
        "Quality" => "Qualidade",
        "Balanced" => "Equilibrado",
        "Performance" => "Desempenho",
        "Ultra performance" => "Ultra desempenho",
        "Borderless" => "Sem bordas",
        "Windowed" => "Janela",
        "Linear" => "Linear",
        "Quadratic" => "Quadrática",
        "Auto" => "Automático",
        "Always" => "Sempre",
        "Launcher" => "Launcher",
        "Low" => "Baixo",
        "Medium" => "Médio",
        "High" => "Alto",
        "Very high" => "Muito alto",
        "Ultra" => "Ultra",
        _ => return None,
    })
}

/// Translates common option choice values.
pub(super) fn choice(text: &str) -> String {
    match text {
        "default" => "padrão".to_owned(),
        "on" => "ligado".to_owned(),
        "off" => "desligado".to_owned(),
        "off (title's)" => "desligado (do jogo)".to_owned(),
        "borderless" => "sem bordas".to_owned(),
        "windowed" => "janela".to_owned(),
        "native" => "nativo".to_owned(),
        "ultra quality" => "ultra qualidade".to_owned(),
        "quality" => "qualidade".to_owned(),
        "balanced" => "equilibrado".to_owned(),
        "performance" => "desempenho".to_owned(),
        "ultra performance" => "ultra desempenho".to_owned(),
        "boost" => "boost".to_owned(),
        "low" => "baixo".to_owned(),
        "medium" => "médio".to_owned(),
        "high" => "alto".to_owned(),
        "very high" => "muito alto".to_owned(),
        "ultra" => "ultra".to_owned(),
        "auto" => "automático".to_owned(),
        "auto (1.5s)" => "automático (1,5 s)".to_owned(),
        "always" => "sempre".to_owned(),
        "keys" => "ícones de teclado".to_owned(),
        "xbox" => "ícones do Xbox".to_owned(),
        "playstation" => "ícones do PlayStation".to_owned(),
        "press Enter" => "aperte Enter".to_owned(),
        "linear" => "linear".to_owned(),
        "quadratic" => "quadrática".to_owned(),
        "Game default" => "Padrão do jogo".to_owned(),
        "standard" => "padrão".to_owned(),
        "natural" => "natural".to_owned(),
        "cinematic" => "cinematográfico".to_owned(),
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
        "Graphics" => "Gráficos",
        "Display" => "Tela",
        "Controls" => "Controles",
        "Key bindings" => "Teclas",
        "Advanced" => "Avançado",
        // Groups.
        "Image quality" => "Qualidade de imagem",
        "Smoothness and response" => "Fluidez e resposta",
        "Detail" => "Detalhe",
        "Effects" => "Efeitos",
        "Experimental" => "Experimental",
        "More" => "Mais",
        "Screen" => "Tela",
        "Brightness and HDR" => "Brilho e HDR",
        "Camera" => "Câmera",
        "Overlays" => "Overlays",
        "Controller" => "Controle",
        "Mouse" => "Mouse",
        "Keyboard" => "Teclado",
        "Driving" => "Direção",
        "On foot" => "A pé",
        "Combat" => "Combate",
        "Vehicles" => "Veículos",
        "Aircraft" => "Aeronaves",
        "Phone and menus" => "Celular e menus",
        "Minigames" => "Minijogos",
        "Layouts and defaults" => "Esquemas e padrões",
        "Rendering" => "Renderização",
        "Engine overrides" => "Ajustes do motor",
        "Console settings that were never tested on PC. Some do nothing, and some can break the picture." => {
            "Opções do console que nunca foram testadas no PC. Algumas não fazem nada e outras podem estragar a imagem."
        }
        "Shadows and ray tracing" => "Sombras e ray tracing",
        "Lighting and fog" => "Iluminação e névoa",
        "Water and reflections" => "Água e reflexos",
        "Textures and distance" => "Texturas e distância",
        "World, vehicles and people" => "Mundo, veículos e pessoas",
        // Hints and facts.
        "Cancel" => "Cancelar",
        "Clear" => "Limpar",
        "Hide" => "Esconder",
        "Move" => "Mover",
        "Change" => "Mudar",
        "Next tab" => "Próxima aba",
        "Game" => "Jogo",
        "Environment" => "Ambiente",
        "Next start" => "Próxima vez",
        "Now" => "Na hora",
        "Now, the picture resets once" => "Na hora, a imagem reinicia uma vez",
        "Now, saved to bindings.ini" => "Na hora, salvo no bindings.ini",
        "Applies" => "Vale",
        "Default" => "Padrão",
        "Press again to reset" => "Aperte de novo para restaurar",
        "Press a key" => "Aperte uma tecla",
        "Apply" => "Aplicar",
        "Reset" => "Restaurar",
        "File:" => "Arquivo:",
        "This run:" => "Nesta partida:",
        "No hooks for this build: the title's settings are not changed." => {
            "Sem ganchos para esta versão: as opções do jogo não mudam."
        }
        "Press any keyboard key or Mouse1..Mouse5 to bind. Esc cancels; Delete clears." => {
            "Aperte uma tecla do teclado ou Mouse1..Mouse5 para definir. Esc cancela; Delete limpa."
        }
        // Statuses.
        "Rebind cancelled." => "Troca de tecla cancelada.",
        "Bound to" => "Definida em",
        "Binding cleared." => "Tecla limpa.",
        "Reset all controls to defaults." => "Todos os controles voltaram ao padrão.",
        "Layout preset applied." => "Esquema aplicado.",
        "Mouse & Keyboard inactive (check Enabled=1 or bindings.ini syntax)." => {
            "Mouse e teclado inativos (confira Enabled=1 ou a sintaxe do bindings.ini)."
        }
        "Could not save bindings.ini." => "Não deu para salvar o bindings.ini.",
        "Could not save settings.ini. Check file access and try again." => {
            "Não deu para salvar o settings.ini. Confira o acesso ao arquivo e tente de novo."
        }
        ", from the next start" => ", a partir da próxima vez",
        // The panel's own words (`larp_overlay::settings::Labels`).
        "Close" => "Fechar",
        "VRAM in use" => "VRAM em uso",
        "Reset to default" => "Restaurar padrão",
        _ => return None,
    })
}
