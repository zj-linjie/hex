//! Only the scoped player is reachable here. Never accept model-supplied coordinates or URLs.
use super::*;
use std::ffi::{CString, c_char};

unsafe extern "C" {
    fn hex_netease(
        action: *const c_char,
        title: *const c_char,
        artist: *const c_char,
        generation: u64,
        valid: extern "C" fn(u64) -> bool,
    ) -> i32;
}

extern "C" fn valid(generation: u64) -> bool {
    generation == GENERATION.load(Ordering::SeqCst)
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Command {
    action: String,
    title: String,
    artist: String,
}

fn decode(value: &Value) -> Result<Command, &'static str> {
    let mut cmd: Command =
        serde_json::from_value(value.clone()).map_err(|_| "请重新说明播放要求。")?;
    cmd.title = cmd.title.trim().to_owned();
    cmd.artist = cmd.artist.trim().to_owned();
    let bounded = [&cmd.title, &cmd.artist]
        .iter()
        .all(|s| s.chars().count() <= 80 && !s.chars().any(char::is_control));
    match cmd.action.as_str() {
        "play" | "pause" | "next" | "previous" if cmd.title.is_empty() && cmd.artist.is_empty() => {
        }
        "song" if !cmd.title.is_empty() && bounded => {}
        _ => return Err("请明确要播放的歌名或控制指令。"),
    }
    Ok(cmd)
}

fn message(status: i32, cmd: &Command) -> Result<String, &'static str> {
    match status {
        0 => Ok(match cmd.action.as_str() {
            "song" if cmd.artist.is_empty() => format!("网易云音乐正在播放《{}》。", cmd.title),
            "song" => format!("网易云音乐正在播放{}的《{}》。", cmd.artist, cmd.title),
            "pause" => "网易云音乐已暂停。".into(),
            "play" => "网易云音乐已开始播放。".into(),
            "next" => "已向网易云音乐发送下一首指令。".into(),
            _ => "已向网易云音乐发送上一首指令。".into(),
        }),
        1 => Err("请先打开网易云音乐。"),
        2 => Err("请在系统设置中允许 Hex 使用辅助功能。"),
        3 => Err("点歌需要 Hex 的屏幕录制权限，授权后请重启 Hex。"),
        4 => Err("没有找到网易云音乐的播放控件，请打开主窗口。"),
        5 => Err("未能确认网易云音乐的搜索框，请打开主窗口再试。"),
        6 => Err("没有找到匹配的歌曲和歌手，请核对名称和音源。"),
        7 => Err("没有确认播放成功，请检查歌曲权限或播放器状态。"),
        8 => Err("网易云音乐窗口已切换，操作已停止。"),
        9 => Err("找到多个同名版本，请指定歌手。"),
        _ => Err("操作已中断，请检查网易云音乐的播放状态。"),
    }
}

pub(super) fn perform(value: &Value, generation: u64) -> Result<String, &'static str> {
    let cmd = decode(value)?;
    let strings = [cmd.action.as_str(), &cmd.title, &cmd.artist]
        .map(|s| CString::new(s).expect("validated command"));
    // SAFETY: the strings live until the synchronous call returns. The callback only reads an atomic.
    let status = unsafe {
        hex_netease(
            strings[0].as_ptr(),
            strings[1].as_ptr(),
            strings[2].as_ptr(),
            generation,
            valid,
        )
    };
    message(status, &cmd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_player_commands() {
        for bad in [
            json!({"action":"song"}),
            json!({"action":"song","title":"a\nb"}),
            json!({"action":"song","title":"  "}),
            json!({"action":"play","url":"file"}),
            json!({"action":"like"}),
            json!({"action":"song","title":"x".repeat(81)}),
        ] {
            assert!(decode(&bad).is_err());
        }
        assert_eq!(
            decode(&json!({"action":"song","title":" 平凡之路 ","artist":" 朴树 "}))
                .unwrap()
                .title,
            "平凡之路"
        );
        assert!(decode(&json!({"action":"pause"})).is_ok());
        assert!(decode(&json!({"action":"play","title":"x"})).is_err());
    }

    #[test]
    fn reports_control_outcomes_without_claiming_unconfirmed_playback() {
        let song = decode(&json!({"action":"song","title":"平凡之路","artist":"朴树"})).unwrap();
        assert_eq!(
            message(0, &song).unwrap(),
            "网易云音乐正在播放朴树的《平凡之路》。"
        );
        let untitled = decode(&json!({"action":"song","title":"平凡之路"})).unwrap();
        assert_eq!(
            message(0, &untitled).unwrap(),
            "网易云音乐正在播放《平凡之路》。"
        );
        let pause = decode(&json!({"action":"pause"})).unwrap();
        assert_eq!(message(0, &pause).unwrap(), "网易云音乐已暂停。");
        assert_eq!(message(1, &song).unwrap_err(), "请先打开网易云音乐。");
        assert!(message(2, &song).unwrap_err().contains("辅助功能"));
        assert!(message(3, &song).unwrap_err().contains("屏幕录制权限"));
        assert!(message(4, &song).unwrap_err().contains("播放控件"));
        assert!(message(5, &song).unwrap_err().contains("搜索框"));
        assert!(message(6, &song).unwrap_err().contains("没有找到匹配"));
        assert!(message(7, &song).unwrap_err().contains("没有确认播放成功"));
        assert_eq!(
            message(8, &song).unwrap_err(),
            "网易云音乐窗口已切换，操作已停止。"
        );
        assert!(message(9, &song).unwrap_err().contains("请指定歌手"));
        assert!(message(10, &song).unwrap_err().contains("操作已中断"));
    }

    #[test]
    fn stale_generation_aborts_before_touching_player() {
        let stale = GENERATION.load(Ordering::SeqCst).wrapping_add(1);
        let result = perform(&json!({"action": "pause"}), stale);
        assert_eq!(
            result.unwrap_err(),
            "操作已中断，请检查网易云音乐的播放状态。"
        );
    }
}
