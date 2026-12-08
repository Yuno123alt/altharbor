use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;

use reqwest::header::HeaderName;

use super::*;
use crate::launcher::{Join, resolve};
use crate::model::{GameServer, LaunchTarget, ServerOrder, ServerPage};

mod transport;
mod fixtures;
mod share;
mod servers;
mod misc;

use fixtures::*;
use share::*;
use transport::*;
