//! Reproducible standalone compile and execution microbenchmarks.
//! cargo run --release -p mireljs --example profile -- 5
#![forbid(unsafe_code)]
use mireljs::{
    Classic, Compiled,
    agent::{Agent, AgentOptions},
};
use std::{hint::black_box, time::Instant};

const CASES: &[(&str, &str, f64)] = &[
    (
        "numeric",
        "(()=>{let n=0;for(let i=0;i<300000;i++)n+=i%7;return n})()",
        899997.0,
    ),
    (
        "calls",
        "(()=>{function f(x){return x+1}let n=0;for(let i=0;i<150000;i++)n+=f(i);return n})()",
        11250075000.0,
    ),
    (
        "props",
        "(()=>{let o={x:0,y:2};for(let i=0;i<200000;i++)o.x+=o.y;return o.x})()",
        400000.0,
    ),
    (
        "alloc",
        "(()=>{let n=0;for(let i=0;i<100000;i++){let o={x:i,y:[i,i+1]};n+=o.y[1]-o.x}return n})()",
        100000.0,
    ),
    (
        "strings",
        "(()=>{let p='',n=0;for(let i=0;i<3000;i++){let x=p+'x',y=p+'y';n+=x.length+y.length;p=x}return n})()",
        9003000.0,
    ),
    (
        "strings_read",
        "(()=>{let s='';for(let i=0;i<30000;i++)s+='x';let n=0;for(let i=0;i<s.length;i++)n+=s.charCodeAt(i);return n})()",
        3600000.0,
    ),
];

fn run(agent: &mut Agent, code: &Compiled, expected: f64) {
    agent.scope(|scope| match scope.run_compiled(code, "benchmark") {
        Classic::Value(value) => assert_eq!(scope.as_number(value), Some(expected)),
        _ => panic!("execution failed"),
    });
}
fn main() {
    let rounds = std::env::args()
        .nth(1)
        .map_or(5, |n| n.parse::<usize>().unwrap());
    let selection = std::env::args().nth(2);
    for round in 0..rounds {
        if selection.as_deref().is_none_or(|s| s == "compile") {
            let statements = "o.alpha+=o.bravo; o.charlie+=o.delta;".repeat(2500);
            let source = format!("function f(o){{{statements}}}");
            let start = Instant::now();
            for _ in 0..8 {
                black_box(Compiled::script(black_box(&source)).unwrap());
            }
            println!("compile,{round},{},{},{}", start.elapsed().as_nanos(), 0, 0);
        }
        for &(name, source, expected) in CASES {
            if selection.as_deref().is_some_and(|s| s != name) {
                continue;
            }
            let code = Compiled::script(source).unwrap();
            let mut agent = Agent::new(AgentOptions::default());
            run(&mut agent, &code, expected);
            agent.collect();
            let before = agent.heap_stats();
            let start = Instant::now();
            for _ in 0..3 {
                run(&mut agent, &code, expected);
            }
            let elapsed = start.elapsed().as_nanos();
            let after = agent.heap_stats();
            println!(
                "{name},{round},{elapsed},{},{}",
                after.committed,
                after.collections - before.collections
            );
        }
    }
}
