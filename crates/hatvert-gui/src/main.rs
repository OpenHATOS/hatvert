//! `hatvert-gui`: Iced desktop front end.

mod form;

use std::time::Duration;

use form::Form;
use hatvert_core::catalog::ImageInfo;
use hatvert_core::client::Client;
use hatvert_core::model::{Host, Vm};
use hatvert_core::protocol::{CreateVmRequest, JobStatus, Request, Response};
use iced::widget::{button, column, container, pick_list, progress_bar, row, scrollable, text, text_input};
use iced::{Element, Fill, Subscription, Task};

fn main() -> iced::Result {
    iced::application("hatvert", App::update, App::view)
        .subscription(App::subscription)
        .run_with(App::new)
}

#[derive(Default)]
enum Screen {
    #[default]
    List,
    NewVm(Form),
    /// Following a create job. `job` is `None` until the service has accepted it.
    Creating {
        job: Option<String>,
        status: Option<JobStatus>,
        error: Option<String>,
    },
}

#[derive(Default)]
struct App {
    hosts: Vec<Host>,
    vms: Vec<Vm>,
    status: String,
    screen: Screen,
}

#[derive(Debug, Clone)]
enum Message {
    Refresh,
    Loaded(Result<(Vec<Host>, Vec<Vm>), String>),
    NewVm,
    ImagesLoaded(Result<Vec<ImageInfo>, String>),
    ImageSelected(ImageInfo),
    NameChanged(String),
    DiskChanged(String),
    CpusChanged(String),
    MemoryChanged(String),
    Submit,
    Created(Result<String, String>),
    Poll,
    JobUpdated(Result<JobStatus, String>),
    Back,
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

async fn load_images() -> Result<Vec<ImageInfo>, String> {
    match Client::default().request(&Request::ListImages).await {
        Ok(Response::Images { images }) => Ok(images),
        Ok(other) => Err(format!("unexpected response: {other:?}")),
        Err(e) => Err(e.to_string()),
    }
}

async fn create(req: CreateVmRequest) -> Result<String, String> {
    match Client::default().request(&Request::CreateVm(req)).await {
        Ok(Response::Job { id }) => Ok(id),
        Ok(other) => Err(format!("unexpected response: {other:?}")),
        Err(e) => Err(e.to_string()),
    }
}

async fn get_job(id: String) -> Result<JobStatus, String> {
    match Client::default().request(&Request::GetJob { id }).await {
        Ok(Response::JobState { status }) => Ok(status),
        Ok(other) => Err(format!("unexpected response: {other:?}")),
        Err(e) => Err(e.to_string()),
    }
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

    /// Poll the service only while a create job is still in flight.
    fn polling(&self) -> bool {
        matches!(
            &self.screen,
            Screen::Creating { job: Some(_), status, error: None }
                if !status.as_ref().is_some_and(JobStatus::is_terminal)
        )
    }

    fn subscription(&self) -> Subscription<Message> {
        if self.polling() {
            iced::time::every(Duration::from_secs(1)).map(|_| Message::Poll)
        } else {
            Subscription::none()
        }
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
            Message::NewVm => Task::perform(load_images(), Message::ImagesLoaded),
            Message::ImagesLoaded(Ok(images)) => {
                self.screen = Screen::NewVm(Form::new(images));
                Task::none()
            }
            Message::ImagesLoaded(Err(e)) => {
                self.status = format!("Can't load the image list: {e}");
                Task::none()
            }
            Message::ImageSelected(image) => self.edit(|f| f.image = Some(image)),
            Message::NameChanged(v) => self.edit(|f| f.name = v),
            Message::DiskChanged(v) => self.edit(|f| f.disk_gib = v),
            Message::CpusChanged(v) => self.edit(|f| f.cpus = v),
            Message::MemoryChanged(v) => self.edit(|f| f.memory_mib = v),
            Message::Submit => {
                let Screen::NewVm(form) = &mut self.screen else { return Task::none() };
                match form.to_request() {
                    Ok(req) => {
                        self.screen = Screen::Creating { job: None, status: None, error: None };
                        Task::perform(create(req), Message::Created)
                    }
                    Err(e) => {
                        form.error = Some(e);
                        Task::none()
                    }
                }
            }
            Message::Created(Ok(id)) => {
                if let Screen::Creating { job, .. } = &mut self.screen {
                    *job = Some(id);
                }
                Task::none()
            }
            Message::Created(Err(e)) => self.fail(e),
            Message::Poll => match &self.screen {
                Screen::Creating { job: Some(id), .. } => {
                    Task::perform(get_job(id.clone()), Message::JobUpdated)
                }
                _ => Task::none(),
            },
            Message::JobUpdated(Ok(update)) => {
                let Screen::Creating { status, .. } = &mut self.screen else { return Task::none() };
                let finished = update.is_terminal();
                *status = Some(update);
                if finished {
                    Task::perform(load(), Message::Loaded)
                } else {
                    Task::none()
                }
            }
            Message::JobUpdated(Err(e)) => self.fail(if e.contains("unknown job") {
                "The service restarted; this job was lost.".to_owned()
            } else {
                e
            }),
            Message::Back => {
                self.screen = Screen::List;
                Task::perform(load(), Message::Loaded)
            }
        }
    }

    fn edit(&mut self, change: impl FnOnce(&mut Form)) -> Task<Message> {
        if let Screen::NewVm(form) = &mut self.screen {
            change(form);
            form.error = None;
        }
        Task::none()
    }

    /// Show `message` on the progress screen; this also stops polling.
    fn fail(&mut self, message: String) -> Task<Message> {
        if let Screen::Creating { error, .. } = &mut self.screen {
            *error = Some(message);
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let body = match &self.screen {
            Screen::List => self.list_view(),
            Screen::NewVm(form) => Self::form_view(form),
            Screen::Creating { status, error, .. } => Self::progress_view(status.as_ref(), error.as_deref()),
        };
        container(body).padding(16).into()
    }

    fn list_view(&self) -> Element<'_, Message> {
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

        column![
            row![
                text("hatvert").size(28),
                button("Refresh").on_press(Message::Refresh),
                button("New VM").on_press(Message::NewVm),
            ]
            .spacing(16),
            text(&self.status),
            scrollable(column![hosts, vms].spacing(24)).height(Fill),
        ]
        .spacing(16)
        .into()
    }

    fn form_view(form: &Form) -> Element<'_, Message> {
        let mut col = column![
            text("New VM").size(28),
            text("Operating system"),
            pick_list(form.images.as_slice(), form.image.as_ref(), Message::ImageSelected),
            text("Name"),
            text_input("fedora", &form.name).on_input(Message::NameChanged),
            text("Disk size (GiB)"),
            text_input("64", &form.disk_gib).on_input(Message::DiskChanged),
            text("CPUs"),
            text_input("4", &form.cpus).on_input(Message::CpusChanged),
            text("Memory (MiB)"),
            text_input("8192", &form.memory_mib).on_input(Message::MemoryChanged),
        ]
        .spacing(8);
        if let Some(error) = &form.error {
            col = col.push(text(error));
        }
        col.push(
            row![
                button("Create").on_press(Message::Submit),
                button("Cancel").on_press(Message::Back),
            ]
            .spacing(16),
        )
        .into()
    }

    fn progress_view<'a>(status: Option<&'a JobStatus>, error: Option<&'a str>) -> Element<'a, Message> {
        let (line, fraction) = match status {
            None => ("Starting…".to_owned(), 0.0),
            Some(JobStatus::Downloading { done, total }) if *total > 0 => (
                format!("Downloading the installer… {}%", done * 100 / total),
                *done as f32 / *total as f32,
            ),
            Some(JobStatus::Downloading { .. }) => ("Downloading the installer…".to_owned(), 0.0),
            Some(JobStatus::Verifying) => ("Verifying the download…".to_owned(), 1.0),
            Some(JobStatus::Starting) => ("Starting the VM…".to_owned(), 1.0),
            Some(JobStatus::Running { vm }) => (format!("{} is running. Its window is open.", vm.spec.name), 1.0),
            Some(JobStatus::Failed { message }) => (format!("Couldn't create the VM: {message}"), 0.0),
        };
        let finished = error.is_some() || status.is_some_and(JobStatus::is_terminal);
        let mut col = column![text("Creating VM").size(28), text(line), progress_bar(0.0..=1.0, fraction)].spacing(12);
        if let Some(error) = error {
            col = col.push(text(error));
        }
        if finished {
            col = col.push(button("Back").on_press(Message::Back));
        }
        col.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hatvert_core::model::{Arch, BackendKind, HostId, VmId, VmSpec, VmState};

    fn creating(status: Option<JobStatus>) -> App {
        App {
            screen: Screen::Creating { job: Some("job-1".into()), status, error: None },
            ..App::default()
        }
    }

    fn vm() -> Vm {
        Vm {
            id: VmId("fedora-ab12cd".into()),
            host: HostId::local(),
            spec: VmSpec {
                name: "fedora".into(),
                backend: BackendKind::AppleVirtualization,
                arch: Arch::Aarch64,
                cpus: 4,
                memory_mib: 8192,
                disk: String::new(),
                cdrom: None,
            },
            state: VmState::Running,
        }
    }

    #[test]
    fn polls_only_while_a_job_is_in_flight() {
        assert!(creating(None).polling());
        assert!(creating(Some(JobStatus::Starting)).polling());
        assert!(!creating(Some(JobStatus::Running { vm: vm() })).polling());
        assert!(!creating(Some(JobStatus::Failed { message: "x".into() })).polling());
        assert!(!App::default().polling());
    }

    #[test]
    fn unknown_job_stops_polling_and_says_the_job_was_lost() {
        let mut app = creating(Some(JobStatus::Downloading { done: 1, total: 2 }));
        let _ = app.update(Message::JobUpdated(Err("service error: unknown job".into())));
        assert!(!app.polling());
        let Screen::Creating { error: Some(error), .. } = &app.screen else { panic!("no error shown") };
        assert!(error.contains("restarted"), "{error}");
    }

    #[test]
    fn job_updates_are_shown_and_a_finished_job_stops_polling() {
        let mut app = creating(None);
        let _ = app.update(Message::JobUpdated(Ok(JobStatus::Verifying)));
        assert!(app.polling());
        let _ = app.update(Message::JobUpdated(Ok(JobStatus::Running { vm: vm() })));
        assert!(!app.polling());
    }

    #[test]
    fn create_failure_is_shown_on_the_progress_screen() {
        let mut app = App { screen: Screen::Creating { job: None, status: None, error: None }, ..App::default() };
        let _ = app.update(Message::Created(Err("a VM named `fedora` already exists".into())));
        let Screen::Creating { error: Some(error), .. } = &app.screen else { panic!("no error shown") };
        assert!(error.contains("already exists"));
        assert!(!app.polling());
    }
}
