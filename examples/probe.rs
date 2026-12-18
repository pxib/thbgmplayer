#[path="../src/pc98.rs"] mod pc98;
mod pmd { #[derive(Debug)] pub struct Timing; }
fn main(){
for i in 2..=5 {
let path = format!(r"D:\Touhou Games\Touhou Project\Touhou PC98 Collection\GAMES\th0{i}j.hdi");
for s in pc98::load_scores(path.as_ref()).unwrap(){
print!("{i}-{} ",s.name);
for b in s.data.iter() {print!("{b:02x}");}
println!();
}
}
}
