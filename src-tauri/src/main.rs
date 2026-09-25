// 隐藏 release 构建下的控制台窗口（Windows）
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    bookmark_manager_lib::run()
}
