include!("reader.rs");
extern "C" {
    fn yni4_sample_v1_measurement(p:*mut u8)->i32;
    fn yni4_sample_v1_nested(id:i32,text:*const u8,n:u64,p:*mut u8)->i32;
}
fn main() {
    let mut m=vec![65535u64,u64::MAX,0,255,0,u64::MAX,0];
    // SAFETY: C borrows initialized exclusive heap words (56 bytes for
    // Measurement, 88 for Nested) and disjoint, live counted input bytes.
    unsafe {
        assert_eq!(yni4_sample_v1_measurement(m.as_mut_ptr().cast()),0);
        assert_eq!((m[0] as u8,m[3] as u8,m[5]),(0,1,2));
        assert_eq!(m[4],1.5f64.to_bits());
        assert_eq!(&m[6].to_le_bytes()[..2],b"AB");
        for id in (0..=2).chain(14..=24) {
            let mut f=vec![65535u64,u64::MAX,0,255,u64::MAX,0,u64::MAX,0,255,u64::MAX,0];
            let text:&[u8]=if id==24 {b"\xc0\x80"} else {b"a\0b"};
            let s=yni4_sample_v1_nested(id,text.as_ptr(),text.len() as u64,f.as_mut_ptr().cast());
            match id {
                0..=2 => {
                    assert_eq!((s,f[0] as u8,f[8] as u8),(0,0,(id!=0) as u8));
                    assert_eq!((f[4],f[6]),(1,1));
                    if id!=0 {assert_eq!(f[9],if id==1 {0} else {3});}
                    assert_eq!((f[3] as u8,f[5] as u8,f[7] as u8),(1,b'A',b'B'));
                    if id==2 {assert_eq!(&f[10].to_le_bytes()[..3],b"a\0b");}
                }
                14..=16 => {
                    assert_eq!((s,f[0] as u8),(0,1));
                    assert_eq!(f[0]>>32,if id==14 {1} else {987});
                    assert_eq!((f[0]>>8) as u8,(id!=14) as u8);
                    if id==15 {assert_eq!(f[1],2);assert_eq!(f[2] as u16,0xff00);}
                    if id==16 {assert_eq!(f[1],0);}
                }
                17|22 => assert_eq!(s,2),
                21 => assert_eq!(s,-1),
                23 => assert_eq!(s,3),
                24 => assert_eq!(s,1),
                _ => assert_eq!(s,id-17),
            }
        }
        // Fault injection is confined to caller storage after a successful call.
        for id in 0..=21 {
            let mut f=Frame::new(88,&[24,64],&[32,48,72]);
            let arg=match id {12|13|16|17=>15,_=>id};
            let s=yni4_sample_v1_nested(arg,b"a\0b".as_ptr(),3,f.ptr());
            if s==0 {
                match id {
                    3|4 => f.0[0]=if id==3 {65535} else {0xff02},
                    5|6 => f.0[8]=if id==5 {255} else {2},
                    7|8 => f.0[3]=if id==7 {255} else {2},
                    9 => f.0[4]=u64::MAX,
                    10 => f.0[6]=4,
                    11 => f.0[7]=255,
                    12|13 => f.0[0]=(f.0[0]&!0xff00)|if id==12 {0xff00} else {0x200},
                    16 => f.0[1]=u64::MAX,
                    17 => f.0[1]=9,
                    _ => {}
                }
            }
            print!("{id} {s}");
            let result=f.validate(s,false).unwrap_or("protocol");
            println!(" {result}");
        }
    }
}
