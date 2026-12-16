//! Finite-stage geometric fractals. Coordinates live in the unit square/triangle.
use crate::{math::Source, detail::{Frame,Request}};
use eframe::egui::{Color32,ColorImage};
use std::sync::atomic::{AtomicBool,AtomicUsize,Ordering};
pub fn applies(s:Source)->bool { matches!(s,Source::SierpinskiTriangle|Source::SierpinskiCarpet|Source::Vicsek|Source::CantorDust|Source::KochSnowflake) }
pub fn classify(s:Source, mut x:f64, mut y:f64, depth:usize)->(bool,usize) {
    if s==Source::SierpinskiTriangle {
        y /= 3f64.sqrt()/2.; x -= y*0.5;
        if x<0. || y<0. || x+y>1. { return (false,0); }
        for n in 0..depth {
            x*=2.; y*=2.;
            if x>=1. { x-=1.; } else if y>=1. { y-=1.; } else if x+y>1. { return (false,n+1); }
        }
    } else {
        if !(0. ..=1.).contains(&x) || !(0. ..=1.).contains(&y) { return (false,0); }
        x=x.min(1.-f64::EPSILON); y=y.min(1.-f64::EPSILON);
        for n in 0..depth {
            x*=3.; y*=3.; let (a,b)=(x.floor() as i32,y.floor() as i32);
            let removed=match s {Source::SierpinskiCarpet=>a==1&&b==1,Source::Vicsek=>(a==1)!=(b==1),Source::CantorDust=>a==1||b==1,_=>false};
            if removed { return (false,n+1); } x-=a as f64; y-=b as f64;
        }
    }
    (true,depth)
}
pub fn home(c:&mut crate::detail::Config,s:Source) {
    if s==Source::KochSnowflake { return crate::koch::home(c); }
    c.center=["0.5".into(),if s==Source::SierpinskiTriangle {"0.4330127018922193"} else {"0.5"}.into()];
    c.span=1.5; c.span_decades=0;
}
pub fn points(s:Source,count:usize,depth:usize)->Vec<[f64;2]> {
    if s==Source::KochSnowflake { return crate::koch::points(count,depth); }
    let mut seed=7u64;
    let mut random=|| { seed=seed.wrapping_mul(6364136223846793005).wrapping_add(1); (seed>>32) as u32 };
    let mut out=Vec::with_capacity(count);
    for _ in 0..count {
        let mut x=random() as f64/u32::MAX as f64;
        let mut y=random() as f64/u32::MAX as f64;
        if s==Source::SierpinskiTriangle { if x+y>1. {x=1.-x;y=1.-y;} x+=y*0.5; y*=3f64.sqrt()/2.; }
        for _ in 0..depth {
            if s==Source::SierpinskiTriangle {
                let vertex=[[0.,0.],[1.,0.],[0.5,3f64.sqrt()/2.]][random() as usize%3];
                x=(x+vertex[0])/2.;y=(y+vertex[1])/2.;
            } else {
                let cells: &[[f64;2]]=match s {
                    Source::SierpinskiCarpet=>&[[0.,0.],[1.,0.],[2.,0.],[0.,1.],[2.,1.],[0.,2.],[1.,2.],[2.,2.]],
                    Source::Vicsek=>&[[0.,0.],[2.,0.],[1.,1.],[0.,2.],[2.,2.]],
                    _=>&[[0.,0.],[2.,0.],[0.,2.],[2.,2.]],
                };
                let cell=cells[random() as usize%cells.len()]; x=(x+cell[0])/3.; y=(y+cell[1])/3.;
            }
        }
        out.push([x,y]);
    }
    out
}
/// Subdivision factor: 2 for the triangle, 3 for the square fractals.
fn factor(s:Source)->f64 { if s==Source::SierpinskiTriangle {2.} else {3.} }
/// One subdivision step of unit coordinates (triangle: u, v ≥ 0, u + v ≤ 1 after the shear;
/// squares: [0, 1]²): Some(child coordinates) or None when the point lies in a removed part.
fn step(s:Source,x:f64,y:f64)->Option<(f64,f64)> {
    if s==Source::SierpinskiTriangle {
        let (x,y)=(x*2.,y*2.);
        if x>=1. { Some((x-1.,y)) } else if y>=1. { Some((x,y-1.)) } else if x+y>1. { None } else { Some((x,y)) }
    } else {
        let (x,y)=(x*3.,y*3.);
        let (a,b)=(x.floor().clamp(0.,2.),y.floor().clamp(0.,2.));
        let removed=match s {Source::SierpinskiCarpet=>a==1.&&b==1.,Source::Vicsek=>(a==1.)!=(b==1.),Source::CantorDust=>a==1.||b==1.,_=>false};
        (!removed).then_some((x-a,y-b))
    }
}
fn inside(s:Source,x:f64,y:f64)->bool {
    if s==Source::SierpinskiTriangle { x>=0.&&y>=0.&&x+y<=1. } else { (0. ..=1.).contains(&x)&&(0. ..=1.).contains(&y) }
}
/// The view centre's path down the subdivision, in arbitrary precision: unit coordinates of
/// the centre inside its cell at each level 0..=k (as f64, relative to that cell). Stops early
/// when the centre falls in a removed part or leaves the shape.
fn centre_path(s:Source,center:&[String;2],levels:usize)->Result<Vec<(f64,f64)>,String> {
    use crate::big::Big;
    let bits=levels as f64*factor(s).log2()+128.;
    let n=((bits/64.).ceil() as usize).clamp(3,20_000);
    let (mut x,mut y)=(Big::parse(&center[0],n)?,Big::parse(&center[1],n)?);
    if s==Source::SierpinskiTriangle {
        // v = y / (√3/2), u = x − v/2
        let half_root3=crate::bigfn::sqrt(&Big::from_i64(3,n),n).mul_f64(0.5,n);
        y=y.div(&half_root3,n);
        x=x.sub(&y.mul_f64(0.5,n),n);
    }
    let mut path=vec![(x.to_f64(),y.to_f64())];
    if !inside(s,path[0].0,path[0].1) { return Ok(path); }
    let f=factor(s) as i64;
    for _ in 0..levels {
        x=x.mul_f64(f as f64,n); y=y.mul_f64(f as f64,n);
        let (fx,fy)=(x.to_f64(),y.to_f64());
        let Some((cx,cy))=step(s,fx/f as f64,fy/f as f64) else { break };
        // Subtract the cell origin exactly (integers), keep the remainder in Big.
        let (ox,oy)=((fx-cx).round(),(fy-cy).round());
        x=x.sub(&Big::from_f64(ox,n),n); y=y.sub(&Big::from_f64(oy,n),n);
        path.push((x.to_f64(),y.to_f64()));
    }
    Ok(path)
}
pub fn render(request:Request,s:Source,cancel:&AtomicBool,progress:&AtomicUsize)->Result<Frame,String> {
    if s==Source::KochSnowflake { return crate::koch::render(request,cancel,progress); }
    let started=std::time::Instant::now();
    let [w,h]=request.size;
    let samples=request.samples;
    let f=factor(s);
    // Unlimited depth: follow the centre's address down to cells about 8× the view (exact
    // arithmetic), then classify each sample from the nearest enclosing ancestor cell in f64.
    let log10_span=request.config.log10_span();
    let unit_span=if s==Source::SierpinskiTriangle {2./3f64.sqrt()} else {1.};
    let levels=((-(log10_span+unit_span.log10())*std::f64::consts::LN_10 - 8f64.ln())/f.ln()).floor().max(0.) as usize;
    let path=centre_path(s,&request.config.center,levels.min(200_000))?;
    let k=path.len()-1;
    let cell_span=10f64.powf(log10_span+(k as f64)*f.log10()); // view width in level-k cell units (×unit_span)
    // Finest level worth classifying: a few levels below the sample spacing.
    let pixel_levels=((w as f64*samples as f64/cell_span).ln()/f.ln()).ceil().max(0.) as usize+3;
    let stage_limit=request.config.iterations;
    let mut pixels=Vec::with_capacity(w*h);
    for y in 0..h {
        if cancel.load(Ordering::Relaxed) { return Err("Cancelled".into()); }
        for x in 0..w {
            let mut rgb=[0u32;3];
            for sy in 0..samples { for sx in 0..samples {
                let offset=request.offset(x as f64+(sx as f64+0.5)/samples as f64,y as f64+(sy as f64+0.5)/samples as f64);
                // Offset in level-k unit coordinates.
                let (ox,oy)=(offset[0]*cell_span,offset[1]*cell_span);
                let (du,dv)=if s==Source::SierpinskiTriangle { let v=oy*2./3f64.sqrt(); (ox-v*0.5,v) } else { (ox,oy) };
                // Climb to the nearest ancestor cell containing the sample.
                let mut m=0; let mut scale=1.;
                let (mut px,mut py)=(path[k].0+du,path[k].1+dv);
                while !inside(s,px,py) && m<k { m+=1; scale/=f; px=path[k-m].0+du*scale; py=path[k-m].1+dv*scale; }
                let base=k-m;
                let (kept,n)=if !inside(s,px,py) { (false,0) } else {
                    let depth=stage_limit.saturating_sub(base).min(pixel_levels+m);
                    let (mut x,mut y,mut gone)=(px,py,None);
                    for j in 0..depth { match step(s,x,y) { Some((a,b))=>{x=a;y=b;} None=>{gone=Some(j+1);break;} } }
                    match gone { Some(j)=>(false,base+j), None=>(true,base+depth) }
                };
                let colour=if kept { crate::detail::shade(12,16.,true,&request.config) } else if n==0 {Color32::from_rgb(7,8,19)} else {
                    // Holes take the palette by removal level (deeper = further along it), at
                    // 70% so the retained dust stays the brightest part.
                    let tint=crate::detail::shade(n*3+18,16.,true,&request.config);
                    Color32::from_rgb((tint.r() as u32*7/10) as u8,(tint.g() as u32*7/10) as u8,(tint.b() as u32*7/10) as u8)
                };
                rgb[0]+=colour.r() as u32;rgb[1]+=colour.g() as u32;rgb[2]+=colour.b() as u32;
            } }
            let count=(samples*samples) as u32;
            pixels.push(Color32::from_rgb((rgb[0]/count) as u8,(rgb[1]/count) as u8,(rgb[2]/count) as u8));
        }
        progress.store(y+1,Ordering::Relaxed);
    }
    Ok(Frame { ifs_backend: None,request,image:ColorImage::new([w,h],pixels),unresolved:0,escaped_iterations:None,field:None,key:None,skipped:0,elapsed:started.elapsed().as_secs_f64()})
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn removed_cells_and_retained_corners() {
        assert!(!classify(Source::SierpinskiCarpet,0.5,0.5,1).0);
        assert!(classify(Source::SierpinskiCarpet,0.1,0.5,1).0);
        assert!(!classify(Source::Vicsek,0.1,0.5,1).0);
        assert!(classify(Source::Vicsek,0.5,0.5,4).0);
        assert!(!classify(Source::CantorDust,0.5,0.1,1).0);
        assert!(classify(Source::CantorDust,0.01,0.01,2).0);
        assert!(!classify(Source::SierpinskiTriangle,0.5,0.3,1).0);
        assert!(classify(Source::SierpinskiTriangle,0.1,0.05,1).0);
    }
    #[test] fn deep_zoom_matches_shallow_at_self_similar_points() {
        // The triangle's fixed point of "bottom-left then bottom-right" (address 01 repeated)
        // looks the same after zooming by 4: compare 1e-1 with 1e-1/4^60 (≈ 1e-37).
        for s in [Source::SierpinskiTriangle,Source::SierpinskiCarpet] {
            let mut v=crate::View::default(); crate::presets::select_source(&mut v,s);
            v.detail.iterations=200;
            // Fixed point of maps 0 then 1: triangle (u,v) = (1/3, 0) → x = 1/3; carpet: cell (0,0) then (2,0) → x = 1/4·…; use exact repeating decimals.
            let (cx,f): (&str,f64)=if s==Source::SierpinskiTriangle {("0.33333333333333333333333333333333333333333333333333333333333333333333333333333333333333",4.)} else {("0.25000000000000000000000000000000000000000000000000000000000000000000000000000000000000",9.)};
            v.detail.center=[cx.into(),"0.000000000000000000000000000000000000000000000000000000000000000000000000000000001".into()];
            let render_at=|l: f64| { let mut c=v.detail.clone(); c.set_log10_span(l); let r=crate::detail::request(&c,[64,48],s,[0.;2],1); crate::detail::render(r,&AtomicBool::new(false),&AtomicUsize::new(0)).unwrap().image };
            let a=render_at(-1.);
            let b=render_at(-1.-30.*f.log10());
            // Kept/removed pattern equal (colours encode the absolute level, so compare brightness classes).
            let colour=crate::detail::shade(12,16.,true,&v.detail);
            let kept=|img:&ColorImage| img.pixels.iter().map(|p| *p==colour).collect::<Vec<_>>();
            let same=kept(&a).iter().zip(kept(&b).iter()).filter(|(x,y)| x==y).count();
            assert!(same as f64>0.97*(64*48) as f64,"{s:?}: {same}/{}",64*48);
            assert!(kept(&b).iter().any(|k|*k) && kept(&b).iter().any(|k|!*k), "{s:?} deep frame flat");
        }
    }
    #[test] fn ternary_cell_counts_match_construction_and_sources_render_flat() {
        for (source,per_stage) in [(Source::SierpinskiCarpet,8usize),(Source::Vicsek,5),(Source::CantorDust,4)] {
            let mut count=0;
            for y in 0..9 { for x in 0..9 { count+=classify(source,(x as f64+0.5)/9.,(y as f64+0.5)/9.,2).0 as usize; } }
            assert_eq!(count,per_stage.pow(2));
        }
        for source in [Source::SierpinskiTriangle,Source::SierpinskiCarpet,Source::Vicsek,Source::CantorDust] {
            let mut v=crate::View::default(); crate::presets::select_source(&mut v,source);
            assert!(v.detail.enabled); assert!(!v.visual.sphere.enabled);
            let request=crate::detail::request(&v.detail,[96,96],source,[0.;2],2);
            let f=crate::detail::render(request,&AtomicBool::new(false),&AtomicUsize::new(0)).unwrap();
            assert!(f.image.pixels.iter().any(|c|*c!=f.image.pixels[0]));
            assert!(crate::control::validate_view(&v).is_ok());
        }
    }
}
