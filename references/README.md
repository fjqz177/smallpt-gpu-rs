# 原作者参考成图

`kevin-beason/` 保存 Kevin Beason 的 [smallpt 主页](http://www.kevinbeason.com/smallpt/)
发布的 9 张 1024×768 原始渲染图。它们用于核对内置场景的还原效果，**不是**本项目的
渲染产物、界面截图或运行时资源；构建和测试都不会读取这些图片。

## 文件清单

| 文件 | 主页位置 | 对照的内置场景 |
|---|---|---|
| `result_25k.png` | 首页主图（点开后的全尺寸原图） | `smallpt_cornell`（`smallpt.cpp` 自带的原版康奈尔盒） |
| `sky.png` | More Scenes 第 1 张 | `sky` |
| `nightsky.png` | More Scenes 第 2 张 | `nightsky` |
| `wada.png` | More Scenes 第 3 张 | `wada` |
| `island.png` | More Scenes 第 4 张 | `island` |
| `wada2.png` | More Scenes 第 5 张 | `wada2` |
| `vista.png` | More Scenes 第 6 张 | `vista`（按此图反推的暮色版，不是 `vista_declaration`） |
| `overlap.png` | More Scenes 第 7 张 | `overlap` |
| `forest.png` | More Scenes 第 8 张 | `forest` |

文件名保持官网原样，每个文件的源 URL 都是
`http://www.kevinbeason.com/smallpt/<文件名>`。

## 来源核对

2026-12-26 从上述主页重新下载九个文件逐个比对：字节数与 SHA-256 均和 `kevin-beason/`
里的本地文件一致，说明保存的是未经重新编码的原图。

| 文件 | SHA-256 |
|---|---|
| `result_25k.png` | `b8fb183b6e322c2ce755581dfa692c5b43adde23450d2fbbe3b0e351ee47d021` |
| `sky.png` | `8bd342429f569684b7ef6061726a0a2fd2f72926cc140d9b6e4b7cf93eb82fc2` |
| `nightsky.png` | `63eb40990a3a5b81a8d404c8fdce06f054815a7dea04398d002f104c7e2ca5d6` |
| `wada.png` | `b6b663d48ac333a7e06a83a62769b8ec353f18030b405fe6056c1053f2a10c12` |
| `island.png` | `035fd3a4ff101c2db574825cce20ab7a61f0ba7289060bee24ab16b134945904` |
| `wada2.png` | `4873798f4bc726ace3bb4d5d3049fbb6c6914f1a5d9833e6d087d96ebe0f40f0` |
| `vista.png` | `64bdfa5e644454701fb690aa84d7c377edba30ff1a159f7693cccd9d49bb88a8` |
| `overlap.png` | `6c0512d8aafaf3b9453d2a8d193d3ecbe03fb07a3cf92db03b75ba51080d2a36` |
| `forest.png` | `e49e9e21f466b38d65904ef22e54ce6034d42eee2ecdd8b814a62c30fa34bd8b` |

## 用途与边界

- [`vista.png`](kevin-beason/vista.png) 与 `extraScenes.txt` 里的 `vista` 声明不是同一版画面，
  内置 `vista` 是按这张图重建的（细节见 [architecture.md](../docs/architecture.md) §4.5.2）。
- [`overlap.png`](kevin-beason/overlap.png) 对应默认的 `offset 0.1`，不是 `offset 140`。
- 其余成图作为对应内置场景的画面基准；场景来源与原声明见 [scenes.md](../docs/scenes.md)。

这些图的著作权归 Kevin Beason。smallpt 主页只明确源码采用 MIT 许可，没有单独说明图片的
许可；这里只作学习对照保留，不应视为本项目的原创素材，也不代表可以再分发这些图片。
