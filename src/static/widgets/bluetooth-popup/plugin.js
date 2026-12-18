const connectedDevices = devices.filter((d) => d.connected);

if (!connectedDevices.length) {
  return candy("network-bluetooth");
}

function candyForDevice(device) {
  const iconName = getIconNameForBTDevice(device);
  if (iconName.includes("Keyboard")) return candy("input-keyboard");
  if (iconName.includes("Mouse")) return candy("input-mouse");
  if (iconName.includes("Phone")) return candy("smartphone");
  if (iconName.includes("Headset") || iconName.includes("Headphone") || iconName.includes("Speaker") || iconName.includes("Audio")) return candy("multimedia-audio-player");
  return candy("network-bluetooth-activated");
}

const deviceIcons = [];
for (let i = 0; i < connectedDevices.length; i++) {
  deviceIcons.push(candyForDevice(connectedDevices[i]));
  if (i !== connectedDevices.length - 1) {
    deviceIcons.push(" ");
  }
}

return [...deviceIcons, " ", candy("network-bluetooth-activated")];
