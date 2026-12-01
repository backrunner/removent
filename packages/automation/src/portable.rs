//! Cross-platform Computer Use & Browser Use bridge for Linux and Windows hosts.
use crate::driver::Driver;
use crate::{Outcome, Provider, check_cancel};
use removent_proto::automation::{Command, Failure};
use serde_json::json;
use tokio_util::sync::CancellationToken;

pub struct Portable {
    driver: Driver,
    control: crate::control::Control,
}

impl Portable {
    pub fn new(control: crate::control::Control, driver: Driver) -> Self {
        Self { driver, control }
    }
}

impl Provider for Portable {
    fn has_idle_work(&self) -> bool {
        self.driver.is_started()
    }

    fn service_idle(&mut self) {
        self.driver.refresh();
    }

    fn invalidate_observations(&mut self) {
        self.driver.invalidate_action_references();
    }

    fn execute(&mut self, command: &Command, cancel: &CancellationToken) -> Outcome {
        check_cancel(cancel)?;
        if matches!(command, Command::Capabilities {}) {
            self.driver.refresh();
            return Ok(json!({
                "version": 1,
                "screen": false,
                "input": false,
                "native_ui": false,
                "can_mutate": self.control.can_mutate(),
                "local_input_monitor": self.control.monitor_status(),
                "cua_driver": self.driver.status(),
                "browser": self.driver.browser_status(),
                "control_handover": true,
                "coordinate_space": "window_pixels",
                "operation_ack": "driver_returned",
            }));
        }
        if matches!(command, Command::DriverTools {}) {
            return self.driver.tools(cancel);
        }
        if let Command::DriverClose { generation } = command {
            return self.driver.close(generation);
        }
        if let Command::Driver {
            generation,
            tool,
            arguments,
        } = command
        {
            return self.driver.execute(generation, *tool, arguments, cancel);
        }
        if matches!(command, Command::State {}) {
            return Ok(json!({
                "apps": [],
                "displays": crate::displays_json(),
                "accessibility": false,
                "screen_recording": false,
                "local_input_monitor": self.control.monitor_status(),
            }));
        }
        Err(Failure::new(
            "unsupported",
            "Use driver_tools and Cua Driver window or browser actions on this platform",
        ))
    }
}
