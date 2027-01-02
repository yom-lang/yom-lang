use crate::bindings::*;

pub fn p0(x: bool, o: Out0) -> i32 { o.ok(x) }
pub fn p1(o: Out1) -> i32 { o.ok() }
pub fn p2(data: &[u8], o: Out2) -> i32 { o.ok(data.len() as u64) }
pub fn p3(a:i8,b:i16,c:i32,d:i64,e:u8,f:u16,g:u32,h:u64,i:f32,j:f64,k:f32,l:f64,
    m:i32,n:i32,p:i32,q:i32,r:i32,s:i32,t:i32,u:i32,v:i32,w:i32,x:i32,y:i32,z:i32,
    aa:i32,ab:i32,ac:i32,ad:i32,ae:i32,af:i32,o:Out3) -> i32 {
    if (a,b,c,d)!=(i8::MIN,i16::MIN,i32::MIN,i64::MIN) ||
        (e,f,g,h)!=(u8::MAX,u16::MAX,u32::MAX,u64::MAX) ||
        (i.to_bits(),j.to_bits(),k.to_bits(),l.to_bits())!=(1<<31,1<<63,1,1) ||
        [m,n,p,q,r,s,t,u,v,w,x,y,z,aa,ab,ac,ad,ae,af]!=std::array::from_fn(|i|i as i32+1) {
        return 3;
    }
    o.ok()
}
pub fn p4(a:f64,b:i32,c:f64,d:i32,e:f64,f:i32,g:f64,h:i32,i:f64,j:i32,k:f64,l:i32,
    m:f64,n:i32,p:f64,q:i32,r:f64,s:i32,t:f64,u:i32,o:Out4) -> i32 {
    let pairs = [a,c,e,g,i,k,m,p,r,t].into_iter().zip([b,d,f,h,j,l,n,q,s,u]);
    o.ok(pairs.map(|(x,y)| x + y as f64).sum())
}
pub fn p5(o: Out5) -> i32 { o.ok(1) }
