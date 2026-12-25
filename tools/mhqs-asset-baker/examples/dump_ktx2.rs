// SPDX-License-Identifier: Apache-2.0
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let bytes = std::fs::read(&args[0]).unwrap();
    let tex = mhqs_asset::decode_ktx2(&bytes).unwrap();
    let (rgba, w, h) = tex.to_rgba_image();
    image::save_buffer(&args[1], rgba, w, h, image::ColorType::Rgba8).unwrap();
    println!("decoded {}x{} -> {}", w, h, args[1]);
}
