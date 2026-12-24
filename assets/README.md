# 应用图标资产

正式图标是**康奈尔盒**方向：把默认场景的珊瑚红墙、暮紫墙、暖色顶灯和材质球压进一枚圆角方形底板。

| 文件 | 内容 | 使用位置 |
|---|---|---|
| `app-icon.svg` | 可编辑的矢量源稿（512×512 viewBox，圆角外透明） | 改图从这里开始 |
| `app-icon.png` | 512×512 RGBA PNG | 运行时窗口/任务栏图标与顶栏标识（均由 `src/branding.rs` 加载） |
| `app-icon.ico` | 16 / 24 / 32 / 48 / 64 / 128 / 256 px 七个尺寸 | `build.rs` 经 `winresource` 写入 Windows exe 资源 |

## 两条独立的图标通道

- **资源管理器 / 桌面快捷方式 / 文件属性**：读 exe 里的 `RT_GROUP_ICON` 资源，由 `build.rs` 从
  `app-icon.ico` 编译进去。没有它，Windows 显示默认白纸图标。
- **打开后的窗口 / 任务栏 / Alt-Tab**：读运行时 `ViewportBuilder::with_icon` 传入的
  `egui::IconData`，由 `branding::window_icon()` 解码 `app-icon.png`。eframe 未收到图标时会
  回退到自带的 egui 默认图标。
- **应用顶栏**：`branding::load_texture()` 把同一 PNG 上传为 egui 纹理，由 `SmallptApp`
  持有；`ui/top_bar.rs` 把它画成 28px 品牌标识。

这几处必须同步更新，否则 exe 和打开后的图标会不一致。`examples/gui_qa.rs` 也使用同一个
`window_icon()`，方便真实窗口验收时看到同一枚图标。

## 修改后如何重新生成

1. 编辑 `app-icon.svg`。
2. 以**透明背景**导出 512×512 的 `app-icon.png`（本资产的圆角外区域是透明的）。
3. 以 `app-icon.png` 为源，生成包含 16、24、32、48、64、128、256 px 的 `app-icon.ico`
   （必须是多尺寸 ICO，不能只有一张 256px 图）。例如 Pillow：

   ```python
   from PIL import Image

   icon = Image.open("app-icon.png").convert("RGBA")
   sizes = [16, 24, 32, 48, 64, 128, 256]
   icon.save("app-icon.ico", format="ICO", sizes=[(s, s) for s in sizes])
   ```

4. `cargo build --release` 会由 `build.rs` 重新写入 exe 图标；`cargo test` 会检查内嵌 PNG
   确实是 512×512、四角透明、中心不透明。
