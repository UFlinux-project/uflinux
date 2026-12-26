// Adapt libddcutil's versioned structures to fixed-size records at the Rust boundary.
#include <ddcutil_c_api.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct monitor_record {
    int index;
    int usb;
    int device;
    unsigned short product;
    unsigned char major, minor;
    unsigned char edid[128];
    char manufacturer[4], model[14], serial[14], connector[32];
};

struct feature_record {
    unsigned short flags;
    unsigned char count;
    unsigned char values[255];
    char name[96], description[256], choices[255][64];
};

static DDCA_Display_Ref *refs;

int monitor_init(int mst) {
    ddca_set_fout(stderr);
    // Some DP MST hubs require the EDID offset and read in one I2C_RDWR.
    // In 3.0.2 the named option is build-dependent. Restrict its internal
    // alias to the verified release so it cannot change meaning on upgrade.
    DDCA_Ddcutil_Version_Spec v = ddca_ddcutil_version();
    const char *options = mst && v.major == 3 && v.minor == 0 && v.micro == 2
        ? "--enable-usb --f30" : "--enable-usb";
    int rc = ddca_init2(options, DDCA_SYSLOG_WARNING, 0, NULL);
    if (rc) return rc;
    return ddca_get_display_refs(false, &refs);
}

int monitor_count(void) {
    int count = 0;
    while (refs && refs[count]) ++count;
    return count;
}

int monitor_info(int index, struct monitor_record *out) {
    DDCA_Display_Info2 *info = NULL;
    int rc = ddca_get_display_info2(refs[index], &info);
    if (rc) return rc;
    out->index = index;
    out->usb = info->path.io_mode == DDCA_IO_USB;
    out->device = out->usb ? info->path.path.hiddev_devno : info->path.path.i2c_busno;
    out->product = info->product_code;
    out->major = info->vcp_version.major;
    out->minor = info->vcp_version.minor;
    memcpy(out->edid, info->edid_bytes, sizeof(out->edid));
    memcpy(out->manufacturer, info->mfg_id, sizeof(out->manufacturer));
    memcpy(out->model, info->model_name, sizeof(out->model));
    memcpy(out->serial, info->sn, sizeof(out->serial));
    memcpy(out->connector, info->drm_card_connector, sizeof(out->connector));
    ddca_free_display_info2(info);
    return 0;
}

int monitor_open(int index, DDCA_Display_Handle *handle) {
    int rc = ddca_validate_display_ref(refs[index], true);
    return rc ? rc : ddca_open_display2(refs[index], false, handle);
}

void monitor_close(DDCA_Display_Handle handle) {
    ddca_close_display(handle);
}

int monitor_capabilities(DDCA_Display_Handle handle, char *out, size_t size, unsigned char *codes) {
    char *raw = NULL;
    DDCA_Capabilities *parsed = NULL;
    int rc = ddca_get_capabilities_string(handle, &raw);
    if (rc) return rc;
    snprintf(out, size, "%s", raw);
    rc = ddca_parse_capabilities_string(raw, &parsed);
    if (parsed) {
        for (int i = 0; i < parsed->vcp_code_ct; ++i)
            codes[parsed->vcp_codes[i].feature_code] = 1;
        if (!rc && parsed->msg_ct) rc = -1;
        ddca_free_parsed_capabilities(parsed);
    }
    free(raw);
    return rc;
}

int monitor_metadata(int index, unsigned char code, struct feature_record *out) {
    DDCA_Feature_Metadata *meta = NULL;
    int rc = ddca_get_feature_metadata_by_dref(code, refs[index], false, &meta);
    if (rc) return rc;
    out->flags = meta->feature_flags;
    if (meta->feature_name) snprintf(out->name, sizeof(out->name), "%s", meta->feature_name);
    if (meta->feature_desc) snprintf(out->description, sizeof(out->description), "%s", meta->feature_desc);
    for (unsigned i = 0; meta->sl_values && i < 255 && meta->sl_values[i].value_name; ++i) {
        out->values[i] = meta->sl_values[i].value_code;
        snprintf(out->choices[i], sizeof(out->choices[i]), "%s", meta->sl_values[i].value_name);
        ++out->count;
    }
    ddca_free_feature_metadata(meta);
    return 0;
}

int monitor_read(DDCA_Display_Handle handle, unsigned char code, unsigned short *value, unsigned short *maximum) {
    DDCA_Non_Table_Vcp_Value result;
    int rc = ddca_get_non_table_vcp_value(handle, code, &result);
    if (!rc) {
        *value = ((unsigned)result.sh << 8) | result.sl;
        *maximum = ((unsigned)result.mh << 8) | result.ml;
    }
    return rc;
}

int monitor_table(DDCA_Display_Handle handle, unsigned char code, unsigned char *out, size_t size) {
    DDCA_Table_Vcp_Value *value = NULL;
    int rc = ddca_get_table_vcp_value(handle, code, &value);
    if (rc) return rc;
    size_t count = value->bytect < size ? value->bytect : size;
    if (count) memcpy(out, value->bytes, count);
    ddca_free_table_vcp_value(value);
    return (int)count;
}

int monitor_write(DDCA_Display_Handle handle, unsigned char code, unsigned short value) {
    return ddca_set_non_table_vcp_value2(handle, code, value >> 8, value & 255);
}

const char *monitor_error(int status) {
    return ddca_rc_desc(status);
}
