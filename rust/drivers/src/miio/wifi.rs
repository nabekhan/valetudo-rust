//! The shared Wi-Fi capability only uses MiIO for standalone status and for
//! configuration. Embedded status belongs to the network interface provider.
use super::{Client, Error, Interface, Options};
use serde_json::{Value, json};

impl Client {
    pub async fn standalone_wifi_status(&self) -> Result<Value, Error> {
        let roborock = self.model().vendor().is_roborock();
        let method = if roborock {
            "get_network_info"
        } else {
            "miIO.info"
        };
        let info = self.command(method, json!([]), Options::default()).await?;
        Ok(status(&info, roborock))
    }

    /// Send a ValetudoWifiConfiguration over the local interface even when
    /// dummycloud is connected. All arguments come from the caller.
    pub async fn set_wifi_configuration(&self, config: &Value) -> Result<(), Error> {
        let params = parameters(config)?;
        self.command(
            "miIO.config_router",
            params,
            Options {
                interface: Interface::Local,
                ..Options::default()
            },
        )
        .await?;
        Ok(())
    }
}

fn parameters(config: &Value) -> Result<Value, Error> {
    let credentials = &config["credentials"];
    let ssid = config["ssid"].as_str().ok_or(Error::InvalidWifi)?;
    let password = credentials["typeSpecificSettings"]["password"]
        .as_str()
        .ok_or(Error::InvalidWifi)?;
    if credentials["type"] != "wpa2_psk" {
        return Err(Error::InvalidWifi);
    }
    if config["metaData"]["force"] != true {
        for (field, value) in [("SSID", ssid), ("Password", password)] {
            // In the original character class the backslash escapes the slash.
            if value.contains([';', '/', '#', '\'', '"']) {
                return Err(Error::WifiParameter(field));
            }
        }
    }
    Ok(
        json!({"ssid":ssid,"passwd":password,"uid":1337,"cc":"de","country_domain":"de","config_type":"app"}),
    )
}

fn status(info: &Value, roborock: bool) -> Value {
    let mut out =
        json!({"__class":"ValetudoWifiStatus","metaData":{},"state":"unknown","details":{}});
    let ap = if roborock { info } else { &info["ap"] };
    if (ap.is_object() || (roborock && ap.is_array())) && ap["bssid"] != "" {
        let (ip, signal) = if roborock {
            (&info["ip"], json!(super::integer(&ap["rssi"])))
        } else {
            (&info["netif"]["localIp"], ap["rssi"].clone())
        };
        out["state"] = json!("connected");
        out["details"] = json!({"ips":[ip],"frequency":"2.4ghz","signal":signal});
        if !roborock || ap.get("ssid").is_some() {
            out["details"]["ssid"] = ap["ssid"].clone();
        }
    } else if roborock && info != "unknown_method" {
        // The Roborock override writes the disconnected state inside details.
        out["details"]["state"] = json!("not_connected");
    } else if !roborock && info.is_object() {
        out["state"] = json!("not_connected");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn status_variants() {
        assert_eq!(
            status(&json!({"ap":{"bssid":""}}), false)["state"],
            "not_connected"
        );
        let rr = status(&json!({"bssid":""}), true);
        assert_eq!(rr["state"], "unknown");
        assert_eq!(rr["details"]["state"], "not_connected");
        assert_eq!(status(&json!("unknown_method"), true)["details"], json!({}));
    }
    #[test]
    fn validation() {
        assert!(matches!(parameters(&Value::Null), Err(Error::InvalidWifi)));
        let mut config = json!({"ssid":"example","credentials":{"type":"wpa2_psk","typeSpecificSettings":{"password":"a\\b"}}});
        assert!(parameters(&config).is_ok());
        for invalid in [";", "/", "#", "'", "\""] {
            config["credentials"]["typeSpecificSettings"]["password"] = json!(invalid);
            assert!(matches!(
                parameters(&config),
                Err(Error::WifiParameter("Password"))
            ));
        }
    }
}
