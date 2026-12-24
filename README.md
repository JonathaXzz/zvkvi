<p align="center"><img src="dist-extra/brand/zvk-logo.png" alt="ZvkVI" width="420"></p>

# ZvkVI

**Port de Grand Theft Auto VI (versão Xbox Series) para PC, só para placas AMD Radeon.** Feito por **jmxzvk**, com foco em RDNA 2 (RX 6000) e Ryzen Zen 3.

**[⬇ Baixar a versão mais nova](https://github.com/JonathaXzz/zvkvi/releases/latest)** · Versão atual: **1.0.8** (22/12/2026) · Licença: GPL-3.0

> **Este repositório não tem nenhum arquivo do jogo.** Você precisa da sua própria cópia da versão de Xbox Series, build **1.0.2.1**. Alguns shaders de substituição (`shaders/replace` e a pasta `shader-replace` do download) vêm do VODKA e são derivados da tradução de shaders do jogo. O projeto é independente e não tem ligação com a Rockstar Games, a Take-Two, a Microsoft ou a AMD.

## O que é

O ZvkVI roda o executável de Xbox Series no Windows, traduzindo os shaders e as chamadas do console para DirectX 12. Ele é uma modificação do [vodka-rdna](https://github.com/VGLALALA/vodka-rdna), que vem do [VODKA](https://github.com/skuza-oss/vodka) e do larp.

São dois programas:

- **`ZvkVI.exe`**: o launcher, em português, onde você escolhe a pasta do jogo, prepara os shaders e muda as opções;
- **`ZvkVI-Motor.exe`**: o motor, que roda o jogo.

## Desempenho medido

PC de teste: **RX 6800 XT 16 GB, Ryzen 7 5700X3D, 16 GB de RAM DDR4-3200, jogo em SSD NVMe, Windows 10.**

| Configuração | Tempo medido | Média real | Na cidade | Fora da cidade | Mostrados com XeSS FG |
| --- | ---: | ---: | ---: | ---: | ---: |
| **1.0.8**, 1080p nativo, PS5 Pro, luz indireta em grade fina, FG 4x | 38 min | **23,5** | 22,6 | 26,0 | **93** |
| Builds de 21 e 22/12, 1080p nativo, PS5 Pro, grade fina, FG 3x e 4x | 44 min | 25,5 | 24,4 | 27,7 | 82 |
| Builds de 21/12, 1080p nativo, PS5 Pro, sem a grade fina, FG 3x | 58 min | 29,8 | 27,8 | 32,2 | 90 |
| 1440p com FSR Ultra Quality, PS5 Pro, FG 3x | 30 min | 28,7 | 27,2 | 31,0 | 86 |
| 1440p com FSR Ultra Quality, sem o PS5 Pro, FG 2x | 14 min | 31,6 | 29,5 | 33,4 | 71 |

Como ler:

- **Média real** são os quadros que o jogo desenha. **Mostrados** são os que chegam ao monitor com o gerador de quadros (FG). A resposta do controle acompanha os reais.
- Os números saem dos logs do motor, em partidas normais, uma leitura a cada ~5 segundos. Não é um benchmark repetido no mesmo lugar, então as linhas não provam que uma versão é mais rápida que a outra.
- "Cidade" são os trechos com 6.500 ou mais desenhos por quadro.
- Todas as linhas usam FSR 4 e ray tracing por hardware.
- **Engasgos na 1.0.8:** 9 acima de 100 ms na partida mais longa, de 31 minutos.

## O que o ZvkVI tem

**Imagem**
- FSR 4 e FSR 3.1, XeSS, e nitidez NIS.
- Geração de quadros por FSR ou XeSS, de 2x a 4x (6x experimental).
- Luz indireta em grade fina, que tira as manchas que se mexem em ambientes internos.
- Resolução nativa de verdade: 1920x1080, e não 1072 linhas.
- Correção da chuva e, como opção, a do clima.
- Perfis Series S, Series X e PS5 Pro.

**Desempenho e estabilidade**
- Motor compilado para Zen 3.
- Leitura direta do disco, sem encher a RAM com o cache do Windows.
- 15 correções no código do próprio jogo, adaptadas do PengVIn e do larp-more-better. Cada uma confere os bytes antes de entrar.
- Anti-Lag 2 e limite de quadros de até 240.
- Medidor que mostra no log onde a placa gasta tempo.

**Launcher e menus**
- Launcher, F9 (desempenho) e F10 (opções no jogo) em português do Brasil.
- Modo de controle: teclado e mouse, só controle, ou os dois.
- Horas de jogo, presença no Discord e a aba Outros Ports.

## Requisitos

| | |
| --- | --- |
| **Placa** | AMD Radeon com ray tracing por hardware (RX 6000 ou mais nova). **Só foi testado na RX 6800 XT.** |
| **Processador** | **AMD Ryzen Zen 3 ou mais novo.** O motor é compilado para Zen 3; em Intel ou em Ryzen mais antigo ele pode fechar ao abrir. |
| **RAM** | 16 GB funcionam no limite. Feche programas pesados. 32 GB é o ideal. |
| **Disco** | ~210 GB para o jogo, de preferência em SSD NVMe. SSD SATA lento causa texturas borradas e pausas. |
| **Sistema** | Windows 10 ou 11 de 64 bits, com driver AMD atualizado. |

## Como instalar

1. Baixe `ZvkVI-1.0.8-win64.zip` na [página de versões](https://github.com/JonathaXzz/zvkvi/releases/latest).
2. Confira o arquivo, se quiser: `Get-FileHash .\ZvkVI-1.0.8-win64.zip` tem que dar o valor do `.sha256`.
3. Extraia numa pasta só dele, fora da pasta do jogo.
4. Abra o `ZvkVI.exe`. Em **Configurações → Launcher → Pastas**, escolha a pasta do jogo.
5. Em **Sistema → Runtimes**, veja se está tudo certo.
6. Prepare os shaders antes da primeira partida. No PC de teste leva cerca de meia hora, uma vez só.
7. Jogue. **F9** mostra o desempenho e **F10** abre as opções.

O ZvkVI não se atualiza sozinho: troque a pasta pela versão nova. As configurações ficam em `%APPDATA%\app.jmxzvk.zvkvi`.

## Dicas

- **Quer mais fps reais?** Teste o upscaler em **Qualidade** no lugar do nativo.
- **Engasgos na cidade?** Programas que "limpam a RAM", como Mem Reduct e o SmartTrim do Process Lasso, tiram a memória do jogo e causam travadas. Desligue ou crie uma exceção para o `ZvkVI-Motor.exe`.
- **Deixe a compilação de shaders sob demanda desligada.** Com ela ligada, áreas novas podem travar por vários segundos.
- **Use DirectX 12.** O modo Vulkan é experimental e pode fechar o jogo.

## Problemas conhecidos

- Trocar o desfoque de movimento ou o gerador de quadros durante o jogo causa uma travada na hora.
- Na cidade, a média real ainda fica entre 22 e 28 fps na RX 6800 XT em 1080p nativo.
- Andando muito rápido, texturas podem demorar a carregar.
- O DLSS 5 (renderização neural) não vem no download e não funciona em RX 6000.

## Compilar

Precisa do Rust 1.98.1 (MSVC), do Node.js e do Windows SDK 10.0.26100 (pelo `dxc.exe`). No PowerShell, na raiz do código:

```powershell
$env:DXC = 'C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\dxc.exe'
$env:VODKA_BUILD_ID = '7a766b766931-20261219100000'   # 12 hex, hífen, 14 dígitos; igual nos dois programas
$env:RUSTFLAGS = '-C target-cpu=znver3'
cargo build --release --locked -p larp                 # target\release\ZvkVI-Motor.exe

Remove-Item Env:RUSTFLAGS
cd launcher
npm ci
npm run build
cd src-tauri
cargo build --release --locked                         # larp-launcher.exe, que vira ZvkVI.exe
```

As DLLs da Microsoft, AMD, Intel, SDL e do modo Vulkan não ficam no código, só no download.

## Créditos

- **[vodka-rdna](https://github.com/VGLALALA/vodka-rdna)**, de VGLALALA: a base deste port. O README original está em [docs/README-vodka-rdna.md](docs/README-vodka-rdna.md).
- **[VODKA](https://github.com/skuza-oss/vodka)**, de skuza, e o **larp**, de onde tudo isso vem.
- **PengVIn**: correções no código do jogo.
- **Victory Bogdy** (GPL-3.0): a estrutura de ray tracing vazia com um triângulo distante, que evita travamento em RDNA 2.
- **[larp-more-better](https://github.com/larp-more-better/larp-more-better)**: memória e estabilidade.
- **larp-weather-fix**, de sov87: a correção do clima.
- Runtimes: AMD FidelityFX, Intel XeSS, Microsoft DirectX 12 Agility SDK, SDL3, vkd3d-proton e DXVK, cada um com a própria licença.

## Licença

[GPL-3.0-or-later](LICENSE), como os projetos de onde ele vem. O código desta página é o código-fonte das versões publicadas aqui. Ele foi modificado a partir do vodka-rdna (commit `01b1772`) entre 19 e 22/12/2026.
