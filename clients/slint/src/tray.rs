slint::slint! {
    export component RbleTray inherits SystemTrayIcon {
        in property <image> bird;
        in property <bool> connected;
        in property <bool> floating;
        in property <bool> mic;
        callback restore;
        callback toggle-float;
        callback mute;
        callback leave;
        callback quit;
        icon: bird;
        tooltip: connected ? (mic ? "Rble · 麦克风已开启" : "Rble · 已静音") : "Rble";
        clicked => { root.restore(); }
        Menu {
            MenuItem { title: "显示 Rble"; activated => { root.restore(); } }
            MenuItem { title: root.floating ? "收起语音悬浮窗" : "显示语音悬浮窗"; enabled: root.connected; activated => { root.toggle-float(); } }
            MenuItem { title: root.mic ? "静音" : "打开麦克风"; enabled: root.connected; activated => { root.mute(); } }
            MenuItem { title: "离开语音"; enabled: root.connected; activated => { root.leave(); } }
            MenuSeparator {}
            MenuItem { title: "退出 Rble"; activated => { root.quit(); } }
        }
    }
}
