// SPDX-License-Identifier: GPL-2.0
/*
 * redmi_tm2409 - Native Xiaomi MiInterface (WMAA) hardware control for the
 * REDMI Book Pro 16 2025 (TM2409).
 *
 * Replaces the mismatched bitland-mifs-wmi driver on TM2409 with the exact
 * command table used by Xiaomi's MiDeviceServiceEntry.dll:
 *   - CMD 0x08: Performance modes (quiet=0x02, turbo=0x03, extreme=0x04
 *               [140 W+ charger], smart=0x09 [picks a level by itself],
 *               saver=0x0A). NTDP in the DSDT selects the matching DPTF power
 *               table. WMAA has no case for 0x01, so writing it does nothing.
 *               + Linux platform_profile integration (suspend-safe)
 *   - CMD 0x10 sub 0x03: Charger check (gates Extreme mode, fail-closed).
 *               WMAA returns 0 when EC.ADPW >= 140 W and 1 when it is lower.
 *   - CMD 0x0A sub 0x05: Hardware mic-mute LED (driven by redmi-keysd; no ALSA trigger)
 *
 * Requires Linux >= 6.14 for class-based platform_profile_register().
 */
#define pr_fmt(fmt) KBUILD_MODNAME ": " fmt

#include <linux/acpi.h>
#include <linux/dmi.h>
#include <linux/leds.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/platform_device.h>
#include <linux/platform_profile.h>
#include <linux/power_supply.h>
#include <linux/string.h>

#define WMAA_PATH	"\\_SB.PC00.WMID.WMAA"
#define BUF_LEN		32
#define OP_GET		0xFA
#define OP_SET		0xFB
#define STATUS_OK	0x80

#define CMD_PERF	0x08
#define CMD_MISC	0x0A
#define SUB_MICMUTE	0x05
#define CMD_BATTERY	0x10
#define SUB_HIGH_AC	0x03

#define MODE_QUIET		0x02
#define MODE_TURBO		0x03
#define MODE_EXTREME		0x04
#define MODE_SMART		0x09
#define MODE_SAVER		0x0A

static acpi_handle wmaa;
static DEFINE_MUTEX(wmaa_lock);
static struct platform_device *pdev;
static struct device *pp_dev;
static bool has_micmute;

static int wmaa_eval(u8 op, u8 cmd, u8 arg1, u8 arg2, u8 *out_buf, size_t out_len)
{
	u8 in[BUF_LEN] = { 0x00, op, 0x00, cmd, arg1, 0x00, arg2 };
	union acpi_object args[3] = {
		{ .integer = { ACPI_TYPE_INTEGER, 0 } },
		{ .integer = { ACPI_TYPE_INTEGER, 1 } },
		{ .buffer = { ACPI_TYPE_BUFFER, BUF_LEN, in } },
	};
	struct acpi_object_list params = { ARRAY_SIZE(args), args };
	struct acpi_buffer out = { ACPI_ALLOCATE_BUFFER, NULL };
	union acpi_object *obj;
	acpi_status status;
	int ret = 0;

	mutex_lock(&wmaa_lock);
	status = acpi_evaluate_object(wmaa, NULL, &params, &out);
	mutex_unlock(&wmaa_lock);
	if (ACPI_FAILURE(status))
		return -EIO;

	obj = out.pointer;
	if (!obj || obj->type != ACPI_TYPE_BUFFER || obj->buffer.length < 7) {
		ret = -EIO;
	} else if (obj->buffer.pointer[1] != STATUS_OK) {
		ret = (obj->buffer.pointer[1] == 0xE0) ? -EOPNOTSUPP : -EIO;
	} else if (out_buf && out_len) {
		size_t n = min_t(size_t, out_len, obj->buffer.length);
		memcpy(out_buf, obj->buffer.pointer, n);
	}
	kfree(obj);
	return ret;
}

static int perf_get_raw(u8 *mode)
{
	u8 buf[BUF_LEN] = {};
	int ret = wmaa_eval(OP_GET, CMD_PERF, 0x00, 0x00, buf, sizeof(buf));

	if (!ret && mode)
		*mode = buf[4];
	return ret;
}

static int perf_set_raw(u8 mode)
{
	return wmaa_eval(OP_SET, CMD_PERF, mode, 0x00, NULL, 0);
}

static int high_power_ac_get(bool *supported)
{
	u8 buf[BUF_LEN] = {};
	int ret = wmaa_eval(OP_GET, CMD_BATTERY, SUB_HIGH_AC, 0x00, buf, sizeof(buf));

	/* The reply must echo the sub-command, so an all-zero buffer never counts. */
	if (!ret && buf[4] != SUB_HIGH_AC)
		ret = -EIO;
	if (!ret && supported)
		*supported = (buf[6] == 0);
	return ret;
}

/* ---- platform_profile integration ---- */

static int tm2409_pp_probe(void *drvdata, unsigned long *choices)
{
	set_bit(PLATFORM_PROFILE_LOW_POWER, choices);
	set_bit(PLATFORM_PROFILE_BALANCED, choices);
	set_bit(PLATFORM_PROFILE_PERFORMANCE, choices);
	return 0;
}

static DEFINE_MUTEX(perf_lock);

/*
 * Every firmware mode maps to one of the three profiles power-profiles-daemon
 * knows, and every profile written reads back as itself. Anything else makes
 * the daemon believe the change was undone and silently stay where it was.
 */
static int tm2409_pp_get(struct device *dev, enum platform_profile_option *profile)
{
	u8 raw = 0;
	int ret;

	mutex_lock(&perf_lock);
	ret = perf_get_raw(&raw);
	mutex_unlock(&perf_lock);
	if (ret) {
		*profile = PLATFORM_PROFILE_BALANCED;
		return 0;
	}

	switch (raw) {
	case MODE_QUIET:
	case MODE_SAVER:
		*profile = PLATFORM_PROFILE_LOW_POWER;
		break;
	case MODE_TURBO:
	case MODE_EXTREME:
		*profile = PLATFORM_PROFILE_PERFORMANCE;
		break;
	default:
		*profile = PLATFORM_PROFILE_BALANCED;
		break;
	}
	return 0;
}

static int tm2409_pp_set(struct device *dev, enum platform_profile_option profile)
{
	bool high_ac = false;
	u8 target, raw = 0;
	int ret = 0;

	mutex_lock(&perf_lock);
	switch (profile) {
	case PLATFORM_PROFILE_LOW_POWER:
		/* Quiet and Saver already are "low-power": keep the user's pick. */
		if (!perf_get_raw(&raw) && (raw == MODE_QUIET || raw == MODE_SAVER))
			goto out;
		target = power_supply_is_system_supplied() > 0 ? MODE_QUIET : MODE_SAVER;
		break;
	case PLATFORM_PROFILE_BALANCED:
		target = MODE_SMART;
		break;
	case PLATFORM_PROFILE_PERFORMANCE:
		/* Turbo and Extreme already are "performance": keep the user's pick. */
		if (!perf_get_raw(&raw) && (raw == MODE_TURBO || raw == MODE_EXTREME))
			goto out;
		if (high_power_ac_get(&high_ac) == 0 && high_ac)
			target = MODE_EXTREME;
		else
			target = MODE_TURBO;
		break;
	default:
		ret = -EOPNOTSUPP;
		goto out;
	}
	ret = perf_set_raw(target);
out:
	mutex_unlock(&perf_lock);
	return ret;
}

static const struct platform_profile_ops tm2409_pp_ops = {
	.probe = tm2409_pp_probe,
	.profile_get = tm2409_pp_get,
	.profile_set = tm2409_pp_set,
};

/* ---- Hardware Mic-Mute LED (CMD 0x0A sub 0x05) ---- */

static enum led_brightness micmute_get(struct led_classdev *cdev)
{
	u8 buf[BUF_LEN] = {};
	int ret = wmaa_eval(OP_GET, CMD_MISC, SUB_MICMUTE, 0x00, buf, sizeof(buf));

	if (ret)
		return LED_OFF;
	/* Firmware: 0x00 = muted (LED ON), 0x01 = open/unmuted (LED OFF) */
	return buf[6] == 0x00 ? LED_ON : LED_OFF;
}

static int micmute_set_blocking(struct led_classdev *cdev, enum led_brightness val)
{
	u8 arg = (val == LED_OFF) ? 0x01 : 0x00;

	return wmaa_eval(OP_SET, CMD_MISC, SUB_MICMUTE, arg, NULL, 0);
}

static struct led_classdev micmute_led = {
	.name = "redmi::micmute",
	.max_brightness = 1,
	.flags = LED_CORE_SUSPENDRESUME,
	.brightness_get = micmute_get,
	.brightness_set_blocking = micmute_set_blocking,
};

/* ---- Sysfs attributes ---- */

static const char *mode_name(u8 raw)
{
	switch (raw) {
	case MODE_QUIET:		return "quiet";
	case MODE_TURBO:		return "turbo";
	case MODE_EXTREME:		return "extreme";
	case MODE_SMART:		return "smart";
	case MODE_SAVER:		return "saver";
	default:			return "unknown";
	}
}

static ssize_t perf_mode_show(struct device *dev, struct device_attribute *attr, char *buf)
{
	u8 raw = 0;
	int ret = perf_get_raw(&raw);

	if (ret)
		return ret;
	return sysfs_emit(buf, "%s\n", mode_name(raw));
}

static ssize_t perf_mode_store(struct device *dev, struct device_attribute *attr,
			       const char *buf, size_t count)
{
	u8 target;
	bool high_ac = false;
	int ret;

	if (sysfs_streq(buf, "quiet"))
		target = MODE_QUIET;
	else if (sysfs_streq(buf, "saver"))
		target = MODE_SAVER;
	else if (sysfs_streq(buf, "turbo"))
		target = MODE_TURBO;
	else if (sysfs_streq(buf, "smart"))
		target = MODE_SMART;
	else if (sysfs_streq(buf, "extreme")) {
		ret = high_power_ac_get(&high_ac);
		if (ret)
			return ret;
		if (!high_ac)
			return -EPERM;
		target = MODE_EXTREME;
	} else {
		return -EINVAL;
	}

	mutex_lock(&perf_lock);
	ret = perf_set_raw(target);
	mutex_unlock(&perf_lock);
	if (ret)
		return ret;
	/* Notify outside perf_lock to preserve lock order (profile_lock -> perf_lock). */
	if (pp_dev)
		platform_profile_notify(pp_dev);
	return count;
}
static DEVICE_ATTR_RW(perf_mode);

static ssize_t perf_mode_raw_show(struct device *dev, struct device_attribute *attr, char *buf)
{
	u8 raw = 0;
	int ret = perf_get_raw(&raw);

	if (ret)
		return ret;
	return sysfs_emit(buf, "0x%02x\n", raw);
}
static DEVICE_ATTR_RO(perf_mode_raw);

static ssize_t high_power_ac_show(struct device *dev, struct device_attribute *attr, char *buf)
{
	bool high_ac = false;
	int ret = high_power_ac_get(&high_ac);

	if (ret)
		return sysfs_emit(buf, "0\n");
	return sysfs_emit(buf, "%u\n", high_ac ? 1 : 0);
}
static DEVICE_ATTR_RO(high_power_ac);

static struct attribute *tm2409_attrs[] = {
	&dev_attr_perf_mode.attr,
	&dev_attr_perf_mode_raw.attr,
	&dev_attr_high_power_ac.attr,
	NULL,
};

static const struct attribute_group tm2409_attr_group = {
	.attrs = tm2409_attrs,
};

static const struct dmi_system_id tm2409_dmi[] __initconst = {
	{
		.matches = {
			DMI_MATCH(DMI_BOARD_NAME, "TM2409"),
		},
	},
	{
		.matches = {
			DMI_MATCH(DMI_PRODUCT_NAME, "REDMI Book Pro 16 2025"),
		},
	},
	{}
};
MODULE_DEVICE_TABLE(dmi, tm2409_dmi);

static int __init redmi_tm2409_init(void)
{
	u8 probe_buf[BUF_LEN] = {};
	int ret;

	if (!dmi_check_system(tm2409_dmi))
		return -ENODEV;

	if (ACPI_FAILURE(acpi_get_handle(NULL, WMAA_PATH, &wmaa))) {
		pr_err("ACPI method %s not found\n", WMAA_PATH);
		return -ENODEV;
	}

	/* Probe optional firmware features safely before exposing them */
	has_micmute = (wmaa_eval(OP_GET, CMD_MISC, SUB_MICMUTE, 0x00, probe_buf, sizeof(probe_buf)) == 0);

	pdev = platform_device_register_simple("redmi_tm2409", PLATFORM_DEVID_NONE, NULL, 0);
	if (IS_ERR(pdev))
		return PTR_ERR(pdev);

	/* Register platform_profile via a local pointer BEFORE creating sysfs so
	 * perf_mode_store() can never observe an ERR_PTR in pp_dev. */
	{
		struct device *reg = platform_profile_register(&pdev->dev, "redmi-tm2409",
							       NULL, &tm2409_pp_ops);
		if (IS_ERR(reg)) {
			pr_warn("platform_profile_register failed: %ld\n", PTR_ERR(reg));
			pp_dev = NULL;
		} else {
			pp_dev = reg;
		}
	}

	ret = sysfs_create_group(&pdev->dev.kobj, &tm2409_attr_group);
	if (ret)
		goto err_pp;
	kobject_uevent(&pdev->dev.kobj, KOBJ_CHANGE);

	if (has_micmute) {
		ret = led_classdev_register(&pdev->dev, &micmute_led);
		if (ret) {
			pr_warn("micmute LED registration failed: %d\n", ret);
			has_micmute = false;
		}
	}

	pr_info("loaded (micmute_led=%d)\n", has_micmute);
	return 0;

err_pp:
	if (pp_dev) {
		platform_profile_remove(pp_dev);
		pp_dev = NULL;
	}
	platform_device_unregister(pdev);
	return ret;
}

static void __exit redmi_tm2409_exit(void)
{
	/* Remove sysfs first so active perf_mode_store() calls drain completely,
	 * then call platform_profile_remove() WITHOUT holding perf_lock (avoids
	 * AB-BA lock inversion with platform_profile's internal profile_lock). */
	sysfs_remove_group(&pdev->dev.kobj, &tm2409_attr_group);
	if (pp_dev) {
		platform_profile_remove(pp_dev);
		pp_dev = NULL;
	}
	if (has_micmute)
		led_classdev_unregister(&micmute_led);
	platform_device_unregister(pdev);
}

module_init(redmi_tm2409_init);
module_exit(redmi_tm2409_exit);

MODULE_LICENSE("GPL");
MODULE_AUTHOR("tdvk-hue");
MODULE_DESCRIPTION("Xiaomi REDMI Book Pro 16 2025 (TM2409) MiInterface WMI control");
