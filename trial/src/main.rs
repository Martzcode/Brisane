#[path = "../../src/sandbox.rs"] mod sandbox;
use ipc_channel::ipc::*; use serde::{Serialize,Deserialize}; use std::process::Command;
#[derive(Serialize,Deserialize)] struct Up{to_child:IpcSender<Down>}
#[derive(Serialize,Deserialize)] struct Down{rx:IpcReceiver<String>,tx:IpcSender<Reply>,mem:IpcSharedMemory,big:Vec<u8>}
#[derive(Serialize,Deserialize)] struct Reply{text:String,mem:IpcSharedMemory,rx:IpcReceiver<String>,big:Vec<u8>}
#[link(name="kernel32")] unsafe extern "system"{fn OpenProcess(a:u32,i:i32,p:u32)->isize;}
fn t<T>(what:&str,r:std::io::Result<T>){if std::env::var_os("QUIET").is_none(){println!("  {what:<34}{}",match r{Ok(_)=>"ALLOWED".into(),Err(e)=>format!("denied ({:?})",e.raw_os_error())})}}
fn probe(main:u32){use std::{fs,net};let h=std::env::var("PROBE_HOME").unwrap();
 t("list user folder",fs::read_dir(&h));t("read git config",fs::read(format!("{h}\\.gitconfig")));
 for (n,f) in [("write to temp",format!("{h}\\AppData\\Local\\Temp\\brisane-probe")),("write to desktop",format!("{h}\\Desktop\\brisane-probe"))]{t(n,fs::write(&f,"x"));let _=fs::remove_file(&f);}
 t("read a system font",fs::read("C:\\Windows\\Fonts\\arial.ttf"));t("start a program",Command::new("C:\\Windows\\System32\\whoami.exe").output());
 t("connect to the internet",net::TcpStream::connect_timeout(&"1.1.1.1:443".parse().unwrap(),std::time::Duration::from_secs(3)));
 for (n,a) in [("open Brisane, copy handles",0x40),("open Brisane, read memory",0x10),("open Brisane, end it",1)]{let r=unsafe{OpenProcess(a,0,main)};t(n,if r!=0{Ok(())}else{Err(std::io::Error::last_os_error())})}}
#[link(name="kernel32")] unsafe extern "system"{fn OpenThread(a:u32,i:i32,p:u32)->isize;fn GetCurrentThreadId()->u32;}
fn child(token:String){let (tx,rx)=channel::<Down>().expect("channel");IpcSender::<Up>::connect(token).expect("connect").send(Up{to_child:tx}).expect("send");
 for _ in 0..2 {let d=rx.recv().expect("down");assert_eq!(d.big.len(),300_000);assert_eq!(&d.mem[..3],b"mem");
 for i in 0..200{assert_eq!(d.rx.recv().unwrap(),format!("m{i}"));}
 let (tx2,rx2)=channel().unwrap();d.tx.send(Reply{text:"hello".into(),mem:IpcSharedMemory::from_bytes(b"back"),rx:rx2,big:vec![7;400_000]}).expect("reply");
 for i in 0..200{tx2.send(format!("r{i}")).unwrap();}}
 std::thread::sleep(std::time::Duration::from_millis(300))}
fn main(){let a:Vec<String>=std::env::args().collect();
 if a.len()>2&&a[1]==sandbox::ARGUMENT{ if a[2]==sandbox::CHECK{return}
  let f=std::env::var("VICTIM").unwrap();
  if f.is_empty(){println!("victim {} {}",std::process::id(),unsafe{GetCurrentThreadId()});}
  else{probe(std::env::var("MAIN").unwrap().parse().unwrap());let v:Vec<u32>=f.split(' ').map(|x|x.parse().unwrap()).collect();
   for (n,h) in [("other page, copy handles",unsafe{OpenProcess(0x40,0,v[0])}),("other page, write memory",unsafe{OpenProcess(0x28,0,v[0])}),("other page, thread",unsafe{OpenThread(0x10,0,v[1])})]{t(n,if h!=0{Ok(())}else{Err(std::io::Error::last_os_error())})}}
  if !f.is_empty(){let names:Vec<_>=std::fs::read_dir(r"\\.\pipe\").map(|d|d.flatten().filter(|e|e.file_name().to_string_lossy().contains("rust-ipc")).collect()).unwrap_or_default();
   let n=names.iter().filter(|e|std::fs::OpenOptions::new().read(true).write(true).open(e.path()).is_ok()).count();println!("  channels seen {}, opened {n}",names.len());for e in &names{if std::fs::OpenOptions::new().read(true).write(true).open(e.path()).is_ok(){println!("  opened {:?}",e.file_name())}}}
  child(a[2].clone());return}
 if a.len()>2&&a[1]=="--stage1"{std::process::exit(sandbox::run(&a[2]).expect("run") as i32)}
 println!("unprepared: {:?}",sandbox::check().map_err(|e|e.to_string()));
 let s=std::time::Instant::now();sandbox::prepare().unwrap();println!("prepare {:?}",s.elapsed());for _ in 0..3{let s=std::time::Instant::now();println!("check {:?} {:?}",sandbox::check(),s.elapsed());}
 unsafe{std::env::set_var("PROBE_HOME",std::env::var("USERPROFILE").unwrap());std::env::set_var("MAIN",std::process::id().to_string());}
 let start=|victim:&str|{use std::io::BufRead;let (server,token)=IpcOneShotServer::<Up>::new().unwrap();let mut c=Command::new(std::env::current_exe().unwrap());c.args(["--stage1",&token]).env("VICTIM",victim);
  if victim.is_empty(){c.stdout(std::process::Stdio::piped());}
  let mut c=c.spawn().unwrap();let (_r,up)=server.accept().expect("accept");let mut l=String::new();if victim.is_empty(){std::io::BufReader::new(c.stdout.take().unwrap()).read_line(&mut l).unwrap();}(c,up,l)};
 let talk=|up:&Up|{for _ in 0..2{let (tx,rx)=channel().unwrap();let (rtx,rrx)=channel::<Reply>().unwrap();
 up.to_child.send(Down{rx,tx:rtx,mem:IpcSharedMemory::from_bytes(b"memory"),big:vec![1;300_000]}).unwrap();for i in 0..200{tx.send(format!("m{i}")).unwrap();}
 let r=rrx.recv().expect("reply");assert_eq!(&r.mem[..],b"back");assert_eq!(r.big.len(),400_000);for i in 0..200{assert_eq!(r.rx.recv().unwrap(),format!("r{i}"));}}};
 let (mut v,vu,line)=start("");let ids=line.trim().strip_prefix("victim ").unwrap().to_owned();
 let (mut c,cu,_)=start(&ids);talk(&cu);talk(&vu);println!("both pages ok, exits {} {}",c.wait().unwrap(),v.wait().unwrap());
}
