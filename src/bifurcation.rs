//! Lift late quadratic-orbit samples above their parameter plane: (Re c, Im c, Re z).
use crate::math::{Dataset,Sample,Settings};
use num_complex::Complex64 as C;
use rayon::prelude::*;
pub fn orbit(c:C,burn:usize,keep:usize)->Option<(Vec<C>,usize,f64)> {
    let mut tail = Vec::new();
    let (period, lyapunov) = orbit_into(c, burn, keep, &mut tail)?;
    Some((tail, period, lyapunov))
}
fn orbit_into(c:C,burn:usize,keep:usize,tail:&mut Vec<C>)->Option<(usize,f64)> {
    tail.clear();
    let mut z=C::new(0.,0.);
    for _ in 0..burn { z=z*z+c; if z.norm_sqr()>4. || !z.re.is_finite() {return None;} }
    tail.reserve(keep*2);
    let mut lyapunov=0.;
    for _ in 0..keep*2 {
        z=z*z+c; if z.norm_sqr()>4. || !z.re.is_finite(){return None;}
        lyapunov+=(2.*z.norm()).max(1e-30).ln(); tail.push(z);
    }
    let period=(1..=keep).find(|p| (tail.len()-keep..tail.len()).all(|j| (tail[j]-tail[j-p]).norm()<1e-6*(1.+tail[j].norm()))).unwrap_or(0);
    tail.copy_within(keep.., 0);
    tail.truncate(keep);
    Some((period,lyapunov/(keep*2) as f64))
}
pub fn generate(cfg:&Settings)->Dataset {
    let n=cfg.resolution.min(220);
    let keep=cfg.bifurcation_samples;
    let mut data=Dataset::default();
    #[derive(Clone, Copy, Default)]
    struct Sheet { start: usize, len: usize }
    let mut sheets=vec![Sheet::default();n*n];
    // Indexed collection retains y/x traversal order regardless of worker completion.
    // Each worker reuses its orbit buffer; only retained samples leave the worker.
    let tiles: Vec<(Vec<Sample>,usize)> = (0..n*n).into_par_iter().map_init(Vec::new, |tail,id| {
        let (x,y)=(id%n,id/n);
        let c=C::new(cfg.bounds[0]+(cfg.bounds[1]-cfg.bounds[0])*x as f64/(n-1) as f64,cfg.bounds[2]+(cfg.bounds[3]-cfg.bounds[2])*y as f64/(n-1) as f64);
        if let Some((period,lyap))=orbit_into(c,cfg.steps,keep,tail) {
            let count=if period>0 {period.min(tail.len())} else {tail.len()};
            tail.truncate(count);
            if period>0 { tail.sort_by(|a,b| a.arg().total_cmp(&b.arg())); }
            let rows=tail.iter().take(count).enumerate().map(|(j,z)| Sample {fields:[c.re,c.im,z.re,z.im,z.norm(),z.arg(),period as f64,j as f64/count as f64,lyap,z.re],status:if period>0 {"periodic attractor"} else if lyap>0. {"chaotic orbit sample"} else {"period unresolved"}}).collect();
            (rows,if period>0 && period<=8 {count} else {0})
        } else {(Vec::new(),0)}
    }).collect();
    data.rows.reserve(tiles.iter().map(|(rows,_)| rows.len()).sum());
    for (i,(rows,len)) in tiles.into_iter().enumerate() {
        sheets[i]=Sheet {start:data.rows.len(),len};
        data.rows.extend(rows);
    }
    // Join only corresponding low-period branches, never across a period boundary or jump.
    for y in 0..n-1 { for x in 0..n-1 {
        let corners=[sheets[y*n+x],sheets[y*n+x+1],sheets[(y+1)*n+x],sheets[(y+1)*n+x+1]];
        let count=corners[0].len;
        if count==0 || corners.iter().any(|c|c.len!=count) {continue;}
        for branch in 0..count {
            let ids=corners.map(|c|c.start+branch);
            let z=ids.map(|j|C::new(data.rows[j].fields[2],data.rows[j].fields[3]));
            if [(0,1),(0,2),(1,3),(2,3)].iter().all(|&(a,b)|(z[a]-z[b]).norm()<0.3) {
                data.faces.extend([[ids[0],ids[1],ids[2]],[ids[1],ids[3],ids[2]]]);
            }
        }
    } }
    // Include the real slice exactly: an even grid otherwise misses Im c = 0.
    if cfg.bounds[2]<=0. && cfg.bounds[3]>=0. {
        let slice: Vec<Vec<Sample>> = (0..n*5).into_par_iter().map_init(Vec::new, |tail,x| {
        let c=C::new(cfg.bounds[0]+(cfg.bounds[1]-cfg.bounds[0])*x as f64/(n*5-1) as f64,0.);
            if let Some((period,lyap))=orbit_into(c,cfg.steps*2,keep,tail) {
                tail.iter().take(if period>0 {period} else {keep}).map(|z| Sample {fields:[c.re,0.,z.re,z.im,z.norm(),z.arg(),period as f64,0.,lyap,z.re],status:"real bifurcation slice"}).collect()
            } else {Vec::new()}
        }).collect();
        data.rows.reserve(slice.iter().map(Vec::len).sum());
        for rows in slice {data.rows.extend(rows);}
    }
    data.warning="Quadratic attractor lift: X=Re(c), Y=Im(c), Z=Re(z). Colours indicate detected period; the real slice shows period doubling. Finite burn-in and sampled periods are numerical evidence, not certification.".into();
    data
}
pub fn colour(row:&Sample)->eframe::egui::Color32 {
    use eframe::egui::Color32;
    let p=row.fields[6] as usize;
    let rgb=match p {1=>[55,195,240],2=>[255,188,60],3=>[160,110,245],4=>[255,105,75],5=>[85,220,150],6=>[225,130,240],8=>[245,95,180],0 if row.fields[8]>0.=>[155,160,235],0=>[95,125,150],_=>[110,220,190]};
    let gain=0.78+0.22*(row.fields[2]*0.7+0.5).clamp(0.,1.);
    Color32::from_rgb((rgb[0] as f64*gain) as u8,(rgb[1] as f64*gain) as u8,(rgb[2] as f64*gain) as u8)
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn quadratic_real_slice_period_doubling_and_escape() {
        assert_eq!(orbit(C::new(0.,0.),400,32).unwrap().1,1);
        assert_eq!(orbit(C::new(-1.,0.),400,32).unwrap().1,2);
        assert_eq!(orbit(C::new(-1.31,0.),800,32).unwrap().1,4);
        assert!(orbit(C::new(1.,0.),100,32).is_none());
        let mut cfg=Settings::default();cfg.resolution=24;cfg.steps=200;
        let data=generate(&cfg);assert!(!data.rows.is_empty());
        assert!(data.rows.iter().any(|r|r.status=="real bifurcation slice"));
        assert!(data.rows.iter().all(|r|r.fields.iter().all(|v|v.is_finite())));
        assert!(!data.faces.is_empty());
        for face in &data.faces { let p=data.rows[face[0]].fields[6]; assert!(face.iter().all(|&j|data.rows[j].fields[6]==p)); }
    }
}
