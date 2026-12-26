//! A small RPC client. It can only reach this machine.

use {
    crate::Failure,
    serde_json::{Value, json},
    std::{
        io::{Read, Write},
        net::{Ipv4Addr, TcpStream},
        time::Duration,
    },
};

pub struct Rpc {
    port: u16,
}

impl Rpc {
    pub fn new(port: &str) -> Result<Self, Failure> {
        Ok(Self {
            port: port.parse()?,
        })
    }

    pub fn call(&self, method: &str, params: Value) -> Result<Value, Failure> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let body = body.to_string();
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port))?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        write!(
            stream,
            "POST / HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer)?;
        let (_, body) = answer
            .split_once("\r\n\r\n")
            .ok_or("the RPC answer has no body")?;
        let mut answer: Value = serde_json::from_str(body)?;
        match answer.get("error") {
            Some(error) => Err(format!("{method}: {error}").into()),
            None => Ok(answer["result"].take()),
        }
    }

    pub fn slot(&self, commitment: &str) -> Result<u64, Failure> {
        let slot = self.call("getSlot", json!([{"commitment": commitment}]))?;
        slot.as_u64().ok_or_else(|| "getSlot: no slot".into())
    }

    pub fn balance(&self, address: &str) -> Result<u64, Failure> {
        let answer = self.call("getBalance", json!([address, {"commitment": "processed"}]))?;
        let balance = answer["value"].as_u64();
        balance.ok_or_else(|| "getBalance: no balance".into())
    }
}
