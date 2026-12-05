#ifndef KUKU_OHOS_HOST_CHECK_NATIVE_API_H
#define KUKU_OHOS_HOST_CHECK_NATIVE_API_H

// Host-side syntax/ABI verification header used ONLY by `scripts/build-ohos.sh` when `OHOS_NDK_HOME`
// is not installed on a developer workstation; real OpenHarmony builds use `<napi/native_api.h>`
// from `$OHOS_NDK_HOME/sysroot/usr/include/napi/native_api.h`.

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct napi_env__* napi_env;
typedef struct napi_value__* napi_value;
typedef struct napi_callback_info__* napi_callback_info;
typedef napi_value (*napi_callback)(napi_env env, napi_callback_info info);

typedef enum {
    napi_ok = 0,
    napi_invalid_arg = 1,
} napi_status;

typedef enum {
    napi_default = 0,
} napi_property_attributes;

typedef enum {
    napi_int8_array = 0,
    napi_uint8_array = 1,
} napi_typedarray_type;

#define NAPI_AUTO_LENGTH ((size_t)-1)

typedef struct {
    const char* utf8name;
    napi_value name;
    napi_callback method;
    napi_callback getter;
    napi_callback setter;
    napi_value value;
    napi_property_attributes attributes;
    void* data;
} napi_property_descriptor;

typedef napi_value (*napi_addon_register_func)(napi_env env, napi_value exports);

typedef struct napi_module {
    int nm_version;
    unsigned int nm_flags;
    const char* nm_filename;
    napi_addon_register_func nm_register_func;
    const char* nm_modname;
    void* nm_priv;
    void* reserved[4];
} napi_module;

void napi_module_register(napi_module* mod);
napi_status napi_define_properties(
    napi_env env,
    napi_value object,
    size_t property_count,
    const napi_property_descriptor* properties);
napi_status napi_get_cb_info(
    napi_env env,
    napi_callback_info cbinfo,
    size_t* argc,
    napi_value* argv,
    napi_value* this_arg,
    void** data);
napi_status napi_create_int32(napi_env env, int32_t value, napi_value* result);
napi_status napi_get_boolean(napi_env env, bool value, napi_value* result);
napi_status napi_create_string_utf8(
    napi_env env,
    const char* str,
    size_t length,
    napi_value* result);
napi_status napi_get_value_string_utf8(
    napi_env env,
    napi_value value,
    char* buf,
    size_t bufsize,
    size_t* result);
napi_status napi_get_value_int32(napi_env env, napi_value value, int32_t* result);
napi_status napi_get_value_int64(napi_env env, napi_value value, int64_t* result);
napi_status napi_get_value_bool(napi_env env, napi_value value, bool* result);
napi_status napi_get_typedarray_info(
    napi_env env,
    napi_value typedarray,
    napi_typedarray_type* type,
    size_t* length,
    void** data,
    napi_value* arraybuffer,
    size_t* byte_offset);
napi_status napi_has_named_property(
    napi_env env,
    napi_value object,
    const char* utf8name,
    bool* result);
napi_status napi_get_named_property(
    napi_env env,
    napi_value object,
    const char* utf8name,
    napi_value* result);
napi_status napi_unwrap(napi_env env, napi_value js_object, void** native_object);

#ifdef __cplusplus
}
#endif

#endif  // KUKU_OHOS_HOST_CHECK_NATIVE_API_H
