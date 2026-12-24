// SPDX-License-Identifier: GPL-2.0
/*
 * redmi_tm2409 - Native Xiaomi MiInterface (WMAA) hardware control for the
 * REDMI Book Pro 16 2025 (TM2409).
 *
 * Replaces the mismatched bitland-mifs-wmi driver on TM2409 with the exact
 * command table used by Xiaomi's MiDeviceServiceEntry.dll:
 *   - CMD 0x08: Performance modes (quiet=0x01, balanced=0x02, turbo=0x03,
 *               extreme=0x04 [high-power AC], smart=0x05, auto 0x09/0x0A)
 *               + Linux platform_profile integration (suspend-safe)
 *   - CMD 0x10 sub 0x03: High-wattage AC check (gates Extreme mode, fail-closed)
 *   - CMD 0x0A sub 0x05: Hardware mic-mute LED (driven by redmi-keysd; no ALSA trigger)
 *   - CMD 0x0A sub 0x06: WildEngine panel overdrive (probed at init)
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
#include <linux/string.h>

#define WMAA_PATH	"\\_SB.PC00.WMID.WMAA"
#define BUF_LEN		32
#define OP_GET		0xFA
#define OP_SET		0xFB
#define STATUS_OK	0x80

#define CMD_PERF	0x08
#define CMD_MISC	0x0A
#define SUB_MICMUTE	0x05
#define SUB_OVERDRIVE	0x06
#define CMD_BATTERY	0x10
#define SUB_HIGH_AC	0x03

#define MODE_QUIET		0x01
#define MODE_BALANCED		0x02
#define MODE_TURBO		0x03
#define MODE_EXTREME		0x04
#define MODE_SMART		0x05
#define MODE_SMART_QUIET	0x09
#define MODE_SMART_BALANCED	0x0A

static acpi_handle wmaa;
static DEFINE_MUTEX(wmaa_lock);
static struct platform_device *pdev;
static struct device *pp_dev;
static bool has_overdrive;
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

	if (!ret && supported)
		*supported = (buf[6] == 1);
	return ret;
}

/* ---- platform_profile integration ---- */

static int tm2409_pp_probe(void *drvdata, unsigned long *choices)
{
	set_bit(PLATFORM_PROFILE_LOW_POWER, choices);
	set_bit(PLATFORM_PROFILE_BALANCED, choices);
	set_bit(PLATFORM_PROFILE_BALANCED_PERFORMANCE, choices);
	set_bit(PLATFORM_PROFILE_PERFORMANCE, choices);
	return 0;
}

static DEFINE_MUTEX(perf_lock);
static bool low_power_req;

static int tm2409_pp_get(struct device *dev, enum platform_profile_option *profile)
{
	u8 raw = 0;
	int ret;

	mutex_lock(&perf_lock);
	ret = perf_get_raw(&raw);
	if (ret) {
		*profile = low_power_req ? PLATFORM_PROFILE_LOW_POWER : PLATFORM_PROFILE_BALANCED;
		mutex_unlock(&perf_lock);
		return 0;
	}

	switch (raw) {
	case MODE_QUIET:
	case MODE_SMART_QUIET:
		*profile = PLATFORM_PROFILE_LOW_POWER;
		break;
	case MODE_TURBO:
		low_power_req = false;
		*profile = PLATFORM_PROFILE_BALANCED_PERFORMANCE;
		break;
	case MODE_EXTREME:
		low_power_req = false;
		*profile = PLATFORM_PROFILE_PERFORMANCE;
		break;
	case MODE_BALANCED:
	case MODE_SMART:
	case MODE_SMART_BALANCED:
	default:
		/* TM2409 EC ignores OP_SET 0x01 (quiet) and stays in 0x02/0x09;
		 * keep LOW_POWER active so power-profiles-daemon & intel_lpmd
		 * can apply balance_power EPP + LPE island parking cleanly. */
		*profile = low_power_req ? PLATFORM_PROFILE_LOW_POWER : PLATFORM_PROFILE_BALANCED;
		break;
	}
	mutex_unlock(&perf_lock);
	return 0;
}

static int tm2409_pp_set(struct device *dev, enum platform_profile_option profile)
{
	bool high_ac = false;
	u8 target;
	int ret;

	switch (profile) {
	case PLATFORM_PROFILE_LOW_POWER:
		target = MODE_QUIET;
		break;
	case PLATFORM_PROFILE_BALANCED:
		target = MODE_BALANCED;
		break;
	case PLATFORM_PROFILE_BALANCED_PERFORMANCE:
		target = MODE_TURBO;
		break;
	case PLATFORM_PROFILE_PERFORMANCE:
		if (high_power_ac_get(&high_ac) == 0 && high_ac)
			target = MODE_EXTREME;
		else
			target = MODE_TURBO;
		break;
	default:
		return -EOPNOTSUPP;
	}

	mutex_lock(&perf_lock);
	ret = perf_set_raw(target);
	if (!ret)
		low_power_req = (profile == PLATFORM_PROFILE_LOW_POWER);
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
	case MODE_BALANCED:		return "balanced";
	case MODE_TURBO:		return "turbo";
	case MODE_EXTREME:		return "extreme";
	case MODE_SMART:		return "smart";
	case MODE_SMART_QUIET:		return "smart-quiet";
	case MODE_SMART_BALANCED:	return "smart-balanced";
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
	else if (sysfs_streq(buf, "balanced"))
		target = MODE_BALANCED;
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
	if (!ret)
		low_power_req = (target == MODE_QUIET);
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

static ssize_t overdrive_show(struct device *dev, struct device_attribute *attr, char *buf)
{
	u8 res[BUF_LEN] = {};
	int ret = wmaa_eval(OP_GET, CMD_MISC, SUB_OVERDRIVE, 0x00, res, sizeof(res));

	if (ret)
		return ret;
	return sysfs_emit(buf, "%u\n", res[6] ? 1 : 0);
}

static ssize_t overdrive_store(struct device *dev, struct device_attribute *attr,
			       const char *buf, size_t count)
{
	bool on;
	int ret = kstrtobool(buf, &on);

	if (ret)
		return ret;
	ret = wmaa_eval(OP_SET, CMD_MISC, SUB_OVERDRIVE, on ? 0x01 : 0x00, NULL, 0);
	return ret ? ret : count;
}
static DEVICE_ATTR_RW(overdrive);

static umode_t tm2409_attr_visible(struct kobject *kobj, struct attribute *attr, int idx)
{
	if (attr == &dev_attr_overdrive.attr && !has_overdrive)
		return 0;
	return attr->mode;
}

static struct attribute *tm2409_attrs[] = {
	&dev_attr_perf_mode.attr,
	&dev_attr_perf_mode_raw.attr,
	&dev_attr_high_power_ac.attr,
	&dev_attr_overdrive.attr,
	NULL,
};

static const struct attribute_group tm2409_attr_group = {
	.attrs = tm2409_attrs,
	.is_visible = tm2409_attr_visible,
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
	has_overdrive = (wmaa_eval(OP_GET, CMD_MISC, SUB_OVERDRIVE, 0x00, probe_buf, sizeof(probe_buf)) == 0);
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

	pr_info("loaded (overdrive=%d micmute_led=%d)\n", has_overdrive, has_micmute);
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
