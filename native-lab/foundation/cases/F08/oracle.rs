use std::mem::{align_of, size_of};
const DATA: [u8;3] = [0,255,0];
const PIXELS: [u8;8] = [255,0,0,255,0,255,0,255];
const IMAGE: usize = 56;
const NESTED: usize = 88;
const _: () = {
    assert!(cfg!(target_endian="little") && size_of::<usize>()==8);
    assert!(size_of::<f32>()==4 && size_of::<f64>()==8 && align_of::<u64>()==8);
    assert!(IMAGE==16+8+8+8+16 && NESTED==24+8+16+16+8+16);
};
// One handwritten Rust signature per operation, independent of oracle.h.
macro_rules! wire {
    ($name:ident ($($arg:ident:$ty:ty),*) $body:block) => {
        #[cfg(provider)] #[no_mangle]
        unsafe extern "C" fn $name($($arg:$ty),*) -> i32 $body
        #[cfg(not(provider))]
        extern "C" { fn $name($($arg:$ty),*) -> i32; }
    }
}
#[cfg(provider)]
use std::sync::atomic::{AtomicI32,Ordering};
#[cfg(provider)]
static COUNT: AtomicI32 = AtomicI32::new(0);
wire!(calls() { COUNT.load(Ordering::Relaxed) });

// SAFETY contract of every provider: C loans a fresh aligned, initialized,
// exclusive frame of the signature's exact size until return. No reference
// escapes; input storage is separate, live, nonnull even for zero length.
#[cfg(provider)]
unsafe fn enter<'a>(ptr:*mut u8,n:usize)-> &'a mut [u8] {
    assert!(!ptr.is_null() && ptr as usize%8==0);
    let p=std::slice::from_raw_parts_mut(ptr,n);
    assert_eq!(&p[..2], &[255,255]);
    assert_eq!(&p[8..16], &[255;8]);
    COUNT.fetch_add(1,Ordering::Relaxed);
    p
}
#[cfg(provider)]
unsafe fn input(b:*const u8,n:u64) {
    assert!(!b.is_null() && matches!(n,0|3));
    assert_eq!(std::slice::from_raw_parts(b,n as usize),&DATA[..n as usize]);
}
wire!(yni4_picture_v1_version(ptr:*mut u8) {
    let p=enter(ptr,24); p[0]=0; p[16..20].copy_from_slice(&1i32.to_le_bytes()); 0
});
wire!(yni4_picture_v1_length(b:*const u8,n:u64,ptr:*mut u8) {
    input(b,n); let p=enter(ptr,24); p[0]=0; p[16..].copy_from_slice(&n.to_le_bytes()); 0
});
wire!(yni4_picture_v1_enabled(b:u8,ptr:*mut u8) {
    let p=enter(ptr,24); assert_eq!(p[16],255); if b>1 {return 1}
    p[0]=0; p[16]=b; 0
});
wire!(yni4_picture_v1_flush(ptr:*mut u8) { enter(ptr,16)[0]=0; 0 });
wire!(yni4_picture_v1_mix(a:f64,b:i32,c:f64,d:i32,e:f64,f:i32,g:f64,h:i32,i:f64,j:i32,
    k:f64,l:i32,m:f64,n:i32,o:f64,q:i32,r:f64,s:i32,t:f64,u:i32,ptr:*mut u8) {
    let p=enter(ptr,24); let mut sum=0.;
    for (index,(x,y)) in [a,c,e,g,i,k,m,o,r,t].into_iter().zip([b,d,f,h,j,l,n,q,s,u]).enumerate() {
        assert_eq!((x,y),(index as f64+0.5,-1-index as i32)); sum+=x+y as f64;
    }
    p[0]=0; p[16..].copy_from_slice(&sum.to_le_bytes()); 0
});
wire!(yni4_picture_v1_limits(a:i8,b:i16,c:i32,d:i64,e:u8,f:u16,g:u32,h:u64,i:f32,j:f64,k:f32,l:f64,
    m:i32,n:i32,o:i32,p:i32,q:i32,r:i32,s:i32,t:i32,u:i32,v:i32,w:i32,x:i32,y:i32,z:i32,
    aa:i32,ab:i32,ac:i32,ad:i32,ae:i32,ptr:*mut u8) {
    assert_eq!((a,b,c,d),(i8::MIN,i16::MIN,i32::MIN,i64::MIN));
    assert_eq!((e,f,g,h),(u8::MAX,u16::MAX,u32::MAX,u64::MAX));
    assert_eq!((i.to_bits(),j.to_bits(),k.to_bits(),l.to_bits()),(1<<31,1<<63,1,1));
    assert_eq!([m,n,o,p,q,r,s,t,u,v,w,x,y,z,aa,ab,ac,ad,ae],std::array::from_fn(|i|i as i32+1));
    enter(ptr,16)[0]=0; 0
});
wire!(yni4_picture_v1_decode(b:*const u8,n:u64,ptr:*mut u8) {
    assert_eq!(n,3); input(b,n); let p=enter(ptr,IMAGE); p[0]=0;
    p[24..28].copy_from_slice(&2u32.to_le_bytes()); p[32..36].copy_from_slice(&1u32.to_le_bytes());
    p[40..48].copy_from_slice(&8u64.to_le_bytes()); p[48..].copy_from_slice(&PIXELS); 0
});
wire!(measurement(ptr:*mut u8) {
    let p=enter(ptr,56); p[0]=0; p[24]=1; p[32..40].copy_from_slice(&1.5f64.to_le_bytes());
    p[40..48].copy_from_slice(&2u64.to_le_bytes()); p[48..50].copy_from_slice(b"AB"); 0
});
wire!(nested(id:i32,ptr:*mut u8) {
    let p=enter(ptr,NESTED); assert_eq!((p[24],p[64]),(255,255));
    match id {
        18..=20 => return id-17, 21=>return -1,
        3=>return 0, 4=>{p[0]=2;return 0},
        12..=17=>{
            p[0]=1; p[24]=2; p[64]=2;
            let code:i32=if id==15 {987} else {1}; p[4..8].copy_from_slice(&code.to_le_bytes());
            if id!=12 { p[1]=match id {13=>2,14=>0,_=>1}; }
            if matches!(id,15|17) {
                let len:u64=if id==15 {2} else {9}; p[8..16].copy_from_slice(&len.to_le_bytes()); p[17]=255;
            }
            return 0
        }
        _=>{}
    }
    p[0]=0; p[1]=2;
    if id!=5 {p[64]=match id {0=>0,6=>2,_=>1};}
    if id!=7 {p[24]=if id==8 {2} else {1};}
    if id!=9 {p[32..40].copy_from_slice(&1u64.to_le_bytes());}
    p[40]=65; let len:u64=if id==10 {4} else {1}; p[48..56].copy_from_slice(&len.to_le_bytes());
    p[56]=if id==11 {255} else {66};
    if id==0 {p[72..].fill(254)} else {
        let bytes:&[u8]=match id {1=>b"",2=>b"a\0b",_=>b"C"};
        p[72..80].copy_from_slice(&(bytes.len() as u64).to_le_bytes()); p[80..80+bytes.len()].copy_from_slice(bytes);
    }
    0
});
fn main() {
    let control=std::env::args().nth(1).map_or(0,|s|s.parse::<i32>().unwrap());
    // SAFETY: single-threaded, abort-only; C run owns all its own allocations.
    #[cfg(provider)] unsafe { extern "C" {fn run(control:i32);} run(control); }
    #[cfg(not(provider))] caller::run(control);
}
#[cfg(not(provider))]
mod caller {
    use super::*;
    struct Frame(Vec<u64>);
    impl Frame {
        fn new(n:usize,markers:&[usize],lengths:&[usize])->Self {
            assert_eq!(n%8,0);
            let mut f=Self(vec![0;n/8]);
            f.0[0]=65535; f.0[1]=u64::MAX;
            for &i in markers {f.0[i/8]=255;}
            for &i in lengths {f.0[i/8]=u64::MAX;}
            f
        }
        fn ptr(&mut self)->*mut u8 { self.0.as_mut_ptr().cast() }
        fn bytes(&self)->&[u8] {
            // SAFETY: u64 has no padding; all bytes initialized, shared only after return.
            unsafe {std::slice::from_raw_parts(self.0.as_ptr().cast(),self.0.len()*8)}
        }
        fn get(&self,off:usize,n:usize)->&[u8] {
            print!(" {off}:{n}"); &self.bytes()[off..off+n]
        }
        fn bit(&self,off:usize)->Option<bool> {
            match self.get(off,1)[0] {0=>Some(false),1=>Some(true),_=>None}
        }
        fn len(&self,off:usize,max:usize)->Option<usize> {
            let n=usize::from_le_bytes(self.get(off,8).try_into().unwrap()); (n<=max).then_some(n)
        }
        fn validate(&self,status:i32,wrong_offset:bool)->Option<&'static str> {
            if status!=0 {return (1..=3).contains(&status).then_some("transport")}
            if self.bit(0)? {
                let code=i32::from_le_bytes(self.get(4,4).try_into().unwrap());
                if !self.bit(1)? {assert_eq!(code,1);return Some("timeout")}
                let n=self.len(8,8)?; assert_eq!(code,987); assert_eq!(self.get(16,n),[0,255]);
                return Some("unknown987:00ff")
            }
            let present=self.bit(64)?;
            let a=self.len(if wrong_offset {48} else {32},3)?; let b=self.len(48,3)?;
            let c=if present {Some(self.len(72,3)?)} else {None};
            assert!(self.bit(24)?);
            let text=|off,n| std::str::from_utf8(self.get(off,n)).ok();
            assert_eq!(text(40,a)?,"A"); assert_eq!(text(56,b)?,"B");
            Some(match c {None=>"absent",Some(0)=>"empty",Some(n)=>{assert_eq!(text(80,n)?,"a\0b");"610062"}})
        }
    }
    pub fn run(control:i32) {
        // SAFETY: each C call borrows a unique initialized frame with exact
        // signature size and a disjoint static slice where needed. No callback,
        // retention, unwind or concurrent access. Vec drops only on caller side.
        unsafe {
            macro_rules! scalar {
                ($size:expr,$markers:expr,$name:ident($($arg:expr),*),$want:expr) => {{
                    let mut f=Frame::new($size,$markers,&[]);
                    assert_eq!($name($($arg,)*f.ptr()),0); assert_eq!(f.bytes()[0],0);
                    let want:&[u8]=$want; assert_eq!(&f.bytes()[16..16+want.len()],want);
                }}
            }
            scalar!(24,&[],yni4_picture_v1_version(),&1i32.to_le_bytes());
            for n in [0u64,3] {scalar!(24,&[],yni4_picture_v1_length(DATA.as_ptr(),n),&n.to_le_bytes());}
            for b in [0,1] {scalar!(24,&[16],yni4_picture_v1_enabled(b),&[b]);}
            assert_eq!(yni4_picture_v1_enabled(2,Frame::new(24,&[16],&[]).ptr()),1);
            scalar!(16,&[],yni4_picture_v1_flush(),&[]);
            scalar!(24,&[],yni4_picture_v1_mix(0.5,-1,1.5,-2,2.5,-3,3.5,-4,4.5,-5,5.5,-6,6.5,-7,7.5,-8,8.5,-9,9.5,-10),&(-5f64).to_le_bytes());
            scalar!(16,&[],yni4_picture_v1_limits(i8::MIN,i16::MIN,i32::MIN,i64::MIN,u8::MAX,u16::MAX,u32::MAX,u64::MAX,
                -0.,-0.,f32::from_bits(1),f64::from_bits(1),1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19),&[]);
            let before=calls(); assert_eq!(before,9);
            let mut f=Frame::new(IMAGE,&[],&[40]);
            assert_eq!(yni4_picture_v1_decode(DATA.as_ptr(),3,f.ptr()),0);
            let p=f.bytes(); assert_eq!(p[0],0); assert_eq!(p[40..48],8u64.to_le_bytes());
            assert_eq!(p[24..28],2u32.to_le_bytes()); assert_eq!(p[32..36],1u32.to_le_bytes()); assert_eq!(p[48..],PIXELS);
            print!("image {} ",calls()-before); for b in p {print!("{b:02x}");} println!();
            let mut f=Frame::new(56,&[24],&[40]); assert_eq!(measurement(f.ptr()),0);
            let p=f.bytes(); assert_eq!(p[0],0); assert_eq!(p[40..48],2u64.to_le_bytes()); assert_eq!(p[24],1);
            assert_eq!(p[32..40],1.5f64.to_le_bytes()); assert_eq!(&p[48..50],b"AB");
            for id in 0..=21 {
                let mut f=Frame::new(NESTED,&[24,64],&[32,48,72]);
                let status=nested(id,f.ptr()); print!("{id} {status}");
                if control==2 && id==3 { f.0[0]=0xff00; }
                if control==1 && id==0 { f.get(72,8); }
                let outcome=f.validate(status,control==3 && id==1).unwrap_or("protocol"); println!(" {outcome}");
            }
            if control==4 { scalar!(16,&[],yni4_picture_v1_flush(),&[]); }
            println!("calls {}",calls());
        }
    }
}
