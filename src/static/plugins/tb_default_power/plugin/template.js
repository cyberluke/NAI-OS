if (!batteries.length) {
  return candy("ac-plug");
}

const averagePercentage = batteries.reduce((total, battery) => total + battery.percentage, 0) / batteries.length;

const isCharging = power.acLineStatus === 1 ||
  batteries.some((battery) => {
    return battery.state === "charging";
  });

let group = [];

if (powerMode === "BetterBattery" || powerMode === "BatterySaver") {
  group.push(candy("battery-profile-powersave"));
  group.push(" ");
} else if (powerMode === "HighPerformance" || powerMode === "MaxPerformance") {
  group.push(candy("battery-profile-performance"));
  group.push(" ");
}

const bucket = averagePercentage >= 90
  ? "100"
  : averagePercentage >= 70
  ? "080"
  : averagePercentage >= 50
  ? "060"
  : averagePercentage >= 30
  ? "040"
  : averagePercentage >= 10
  ? "020"
  : "000";

group.push(candy(isCharging ? `battery-${bucket}-charging` : `battery-${bucket}`));
group.push(" ");
group.push(averagePercentage);
group.push("%");

return group;
