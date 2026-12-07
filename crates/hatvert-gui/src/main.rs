//! `hatvert-gui`: Iced desktop front end.

use hatvert_core::client::Client;
use hatvert_core::model::{Host, Vm};
use hatvert_core::protocol::{Request, Response};
use iced::widget::{button, column, container, row, scrollable, text};
use iced::{Element, Fill, Task};

fn main() -> iced::Result {
    iced::application("hatvert", App::update, App::view).run_with(App::new)
}

#[derive(Default)]
struct App {
    hosts: Vec<Host>,
    vms: Vec<Vm>,
    status: String,
}

#[derive(Debug, Clone)]
enum Message {
    Refresh,
    Loaded(Result<(Vec<Host>, Vec<Vm>), String>),
}

async fn load() -> Result<(Vec<Host>, Vec<Vm>), String> {
    let client = Client::default();
    let hosts = match client.request(&Request::ListHosts).await {
        Ok(Response::Hosts { hosts }) => hosts,
        Ok(other) => return Err(format!("unexpected response: {other:?}")),
        Err(e) => return Err(e.to_string()),
    };
    let vms = match client.request(&Request::ListVms).await {
        Ok(Response::Vms { vms }) => vms,
        Ok(other) => return Err(format!("unexpected response: {other:?}")),
        Err(e) => return Err(e.to_string()),
    };
    Ok((hosts, vms))
}

impl App {
    fn new() -> (Self, Task<Message>) {
        (
            Self {
                status: "Connecting to hatvertd…".to_owned(),
                ..Self::default()
            },
            Task::perform(load(), Message::Loaded),
        )
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Refresh => Task::perform(load(), Message::Loaded),
            Message::Loaded(Ok((hosts, vms))) => {
                self.status = format!("{} host(s), {} VM(s)", hosts.len(), vms.len());
                self.hosts = hosts;
                self.vms = vms;
                Task::none()
            }
            Message::Loaded(Err(e)) => {
                self.status = format!("Service unavailable: {e}");
                Task::none()
            }
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let hosts = self
            .hosts
            .iter()
            .fold(column![text("Hosts").size(20)].spacing(4), |col, h| {
                col.push(text(format!("{} ({})", h.name, h.id)))
            });

        let vms = if self.vms.is_empty() {
            column![text("Virtual machines").size(20), text("None yet")].spacing(4)
        } else {
            self.vms
                .iter()
                .fold(column![text("Virtual machines").size(20)].spacing(4), |col, vm| {
                    col.push(text(format!(
                        "{} on {}: {} [{}] {} vCPU, {} MiB",
                        vm.spec.name,
                        vm.host,
                        vm.state,
                        vm.spec.backend,
                        vm.spec.cpus,
                        vm.spec.memory_mib
                    )))
                })
        };

        container(
            column![
                row![
                    text("hatvert").size(28),
                    button("Refresh").on_press(Message::Refresh)
                ]
                .spacing(16),
                text(&self.status),
                scrollable(column![hosts, vms].spacing(24)).height(Fill),
            ]
            .spacing(16),
        )
        .padding(16)
        .into()
    }
}
