//! 托盘状态图标：内嵌产品 logo 的 32×32 RGBA，按状态做色调变换。
//! 不再画抽象圆点——托盘里直接认得出是同一个产品。
//! 四态同一轮廓：运行=原色、切换中=琥珀、失败=红、停止=去饱和灰。

use tray_icon::Icon;

const SIZE: u32 = 32;
/// 由 assets/tray-32.rgba 生成（sharp 从透明底 logo 缩放导出），编译期内嵌
const BASE: &[u8] = include_bytes!("../assets/tray-32.rgba");

/// 按通道系数变换 RGBA，alpha 原样保留。
fn tint(rgba: &[u8], r: f32, g: f32, b: f32, desaturate: f32) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for ch in rgba.chunks_exact(4) {
        let (cr, cg, cb) = (ch[0] as f32, ch[1] as f32, ch[2] as f32);
        let gray = 0.299 * cr + 0.587 * cg + 0.114 * cb;
        let mix = |v: f32, gray: f32| v * (1.0 - desaturate) + gray * desaturate;
        out.push((mix(cr, gray) * r).clamp(0.0, 255.0) as u8);
        out.push((mix(cg, gray) * g).clamp(0.0, 255.0) as u8);
        out.push((mix(cb, gray) * b).clamp(0.0, 255.0) as u8);
        out.push(ch[3]);
    }
    out
}

fn build(rgba: Vec<u8>) -> Icon {
    Icon::from_rgba(rgba, SIZE, SIZE).expect("图标尺寸固定，构造不会失败")
}

/// 原色 logo（运行中）。
pub fn normal() -> Icon {
    build(BASE.to_vec())
}

/// 琥珀色（启动中 / 停止中）。
pub fn busy() -> Icon {
    build(tint(BASE, 1.0, 0.72, 0.25, 0.25))
}

/// 红色（启动失败）。
pub fn failed() -> Icon {
    build(tint(BASE, 1.0, 0.35, 0.35, 0.30))
}

/// 去饱和（已停止）。
pub fn stopped() -> Icon {
    build(tint(BASE, 0.55, 0.58, 0.62, 0.85))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_rgba_has_expected_size() {
        assert_eq!(BASE.len(), (SIZE * SIZE * 4) as usize);
    }

    #[test]
    fn tint_keeps_alpha_and_shifts_color() {
        let src = [200u8, 100, 50, 255];
        let out = tint(&src, 1.0, 0.5, 0.5, 0.0);
        assert_eq!(out[0], 200);
        assert_eq!(out[1], 50);
        assert_eq!(out[3], 255, "alpha 不能被色调变换吃掉");
    }

    #[test]
    fn stopped_is_desaturated() {
        let out = tint(&[200, 100, 50, 255], 1.0, 1.0, 1.0, 1.0);
        assert_eq!(out[0], out[1]);
        assert_eq!(out[1], out[2]);
    }
}
