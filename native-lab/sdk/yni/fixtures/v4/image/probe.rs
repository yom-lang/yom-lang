extern "C" {
    fn yni4_picture_v1_decode(data:*const u8,n:u64,p:*mut u8)->i32;
}
fn main() {
    let mut frame=vec![65535u64,u64::MAX,0,0,0,u64::MAX,0];
    let data=[0,255,0];
    // SAFETY: live disjoint data and exclusive 56 initialized aligned bytes.
    unsafe { assert_eq!(yni4_picture_v1_decode(data.as_ptr(),3,frame.as_mut_ptr().cast()),0); }
    for word in frame { for b in word.to_le_bytes() { print!("{b:02x}"); } }
    println!();
}
