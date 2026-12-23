//! End to end, against the real server and against one that lies.
//! Every device has its own `Proxy`, so the network can fail, wait or lie for one of them only.
mod flows;
mod hostile;
mod moving;
mod replace;
mod review;
mod stolen;
mod support;
