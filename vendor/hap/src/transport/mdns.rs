use std::net::IpAddr;

use libmdns::{Responder, Service};
use log::debug;

use crate::pointer;

/// An mDNS Responder. Used to announce the Accessory's name and HAP TXT records to potential controllers.
pub struct MdnsResponder {
    config: pointer::Config,
    responder: Responder,
    service: Option<Service>,
    task: Option<Box<dyn futures::Future<Output = ()> + Unpin + std::marker::Send>>,
    allowed_ips: Vec<IpAddr>,
    hostname: String,
}

impl MdnsResponder {
    /// Creates a new mDNS Responder.
    pub async fn new(config: pointer::Config) -> Self {
        let (allowed_ips, hostname) = {
            let c = config.lock().await;
            let device: String = c.device_id.to_string().replace(':', "").to_ascii_lowercase();
            (vec![c.host], format!("homed-bridge-{device}"))
        };
        let (responder, task) = libmdns::Responder::with_default_handle_and_ip_list_and_hostname(
            allowed_ips.clone(),
            hostname.clone(),
        )
        .expect("creating mDNS responder");

        MdnsResponder {
            config,
            responder,
            service: None,
            task: Some(task),
            allowed_ips,
            hostname,
        }
    }

    /// Derives new mDNS TXT records from the server's `Config`.
    pub async fn update_records(&mut self) {
        debug!("attempting to set mDNS records");

        self.service = None;

        let c = self.config.lock().await;

        let name = c.name.clone();
        let port = c.port;
        let tr = c.txt_records();

        drop(c);

        let records: Vec<&str> = tr.iter().map(String::as_str).collect();
        self.service = Some(self.responder.register("_hap._tcp".into(), name, port, &records));

        debug!("setting mDNS records: {:?}", &tr);
    }

    /// Returns the mDNS task to throw on a scheduler.
    pub fn run_handle(&mut self) -> Box<dyn futures::Future<Output = ()> + Unpin + std::marker::Send> {
        match self.task.take() {
            Some(task) => task,
            // if the task handle is gone, recreate the whole responder
            None => {
                let (responder, task) = libmdns::Responder::with_default_handle_and_ip_list_and_hostname(
                    self.allowed_ips.clone(),
                    self.hostname.clone(),
                )
                .expect("creating mDNS responder");
                self.responder = responder;

                task
            },
        }
    }
}
