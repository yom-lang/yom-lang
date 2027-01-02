extern "C" {
    fn yni4_picture_v1_version(p:*mut u8)->i32;
    fn yni4_picture_v1_length(data:*const u8,n:u64,p:*mut u8)->i32;
    fn yni4_picture_v1_enabled(b:u8,p:*mut u8)->i32;
    fn yni4_picture_v1_flush(p:*mut u8)->i32;
    fn yni4_picture_v1_mix(a:f64,b:i32,c:f64,d:i32,e:f64,f:i32,g:f64,h:i32,i:f64,j:i32,
        k:f64,l:i32,m:f64,n:i32,o:f64,q:i32,r:f64,s:i32,t:f64,u:i32,p:*mut u8)->i32;
    fn yni4_picture_v1_limits(a:i8,b:i16,c:i32,d:i64,e:u8,f:u16,g:u32,h:u64,i:f32,j:f64,k:f32,l:f64,
        m:i32,n:i32,o:i32,p:i32,q:i32,r:i32,s:i32,t:i32,u:i32,v:i32,w:i32,x:i32,y:i32,z:i32,
        aa:i32,ab:i32,ac:i32,ad:i32,ae:i32,ptr:*mut u8)->i32;
}
fn main() {
    let data=[0u8,255,0];
    // SAFETY: heap words are initialized and aligned, exclusive for each
    // call; inputs are disjoint and live. Invalid lengths must fail before use.
    unsafe {
        macro_rules! invoke {
            ($name:ident($($arg:expr),*), $slot:expr, $want:expr) => {{
                let mut frame=vec![65535u64,u64::MAX];
                if let Some(marker)=$slot { frame.push(marker); }
                assert_eq!($name($($arg,)*frame.as_mut_ptr().cast()),0);
                assert_eq!(frame[0] as u8,0);
                if frame.len()==3 {assert_eq!(frame[2],$want);}
            }}
        }
        invoke!(yni4_picture_v1_version(),Some(0),1);
        for n in [0,3] {invoke!(yni4_picture_v1_length(data.as_ptr(),n),Some(0),n);}
        for b in [0,1] {invoke!(yni4_picture_v1_enabled(b),Some(255),b as u64);}
        let frame=|| vec![65535u64,u64::MAX,255];
        assert_eq!(yni4_picture_v1_enabled(2,frame().as_mut_ptr().cast()),1);
        assert_eq!(yni4_picture_v1_length(std::ptr::null(),0,frame().as_mut_ptr().cast()),1);
        assert_eq!(yni4_picture_v1_length(data.as_ptr(),u64::MAX,frame().as_mut_ptr().cast()),2);
        invoke!(yni4_picture_v1_flush(),None,0);
        invoke!(yni4_picture_v1_mix(0.5,-1,1.5,-2,2.5,-3,3.5,-4,4.5,-5,5.5,-6,6.5,-7,7.5,-8,8.5,-9,9.5,-10),Some(0),(-5f64).to_bits());
        invoke!(yni4_picture_v1_limits(i8::MIN,i16::MIN,i32::MIN,i64::MIN,u8::MAX,u16::MAX,u32::MAX,u64::MAX,
            -0.,-0.,f32::from_bits(1),f64::from_bits(1),1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19),None,0);
    }
}
