//! 把正式图标写进 Windows 可执行文件的资源段。
//!
//! 这一步决定资源管理器和桌面快捷方式看到的 exe 图标；窗口/任务栏的运行时图标在
//! `src/branding.rs` 中从同一份 PNG 读取。两者都不可省略。

fn main() {
    println!("cargo:rerun-if-changed=assets/app-icon.ico");

    // build.rs 在宿主上执行，判断交叉编译目标要读 Cargo 注入的环境变量，而不是
    // `cfg!(target_os = "windows")`。
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/app-icon.ico");
        resource
            .compile()
            .expect("嵌入 Windows 应用图标失败（MSVC 工具链需要 Windows SDK 的 rc.exe）");
    }
}
