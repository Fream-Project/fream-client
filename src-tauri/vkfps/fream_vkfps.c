/*
 * Fream frame time layer (Vulkan implicit layer "VK_LAYER_FREAM_frametime").
 *
 * Loaded into a game only when Fream starts it with FREAM_VKFPS=1 (manifest `enable_environment`). It counts the
 * game's presents (vkQueuePresentKHR) and sends each frame time to Fream's in-game overlay over a System V
 * message queue (key FREAM_VKFPS_KEY). Nothing else is touched; a full queue just drops messages.
 *
 * Why a layer: gamescope does not report frame times while it runs as a window on the desktop (measured
 * 2026-11-14: its MangoHud messages and its stats file only exist with the headless / DRM backends), and counting
 * frames of its PipeWire stream costs GPU time (+4..13 % at 5120x1440). DXVK / VKD3D (Proton) and native Vulkan
 * games present through this function.
 *
 * Built for x86_64 and x86 by src-tauri/build.rs; embedded into Fream and written to ~/.cache/fream/vkfps.
 */
#include <pthread.h>
#include <stdint.h>
#include <string.h>
#include <sys/ipc.h>
#include <sys/msg.h>
#include <time.h>
#include <unistd.h>
#include <vulkan/vk_layer.h>
#include <vulkan/vulkan.h>

#define FREAM_VKFPS_KEY 0x46524d31 /* "FRM1" */
#define MAX_ENTRIES 64

#define EXPORT __attribute__((visibility("default")))

struct frame_msg {
    long mtype;
    uint32_t version; /* 1 */
    uint32_t pid;
    uint64_t frametime_ns;
};

/* Dispatch tables, keyed by the loader's dispatch pointer (shared by an object and its children). */
struct instance_entry {
    void *key;
    PFN_vkGetInstanceProcAddr gipa;
    PFN_vkDestroyInstance destroy;
};
struct device_entry {
    void *key;
    PFN_vkGetDeviceProcAddr gdpa;
    PFN_vkDestroyDevice destroy;
    PFN_vkQueuePresentKHR present;
};

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static struct instance_entry instances[MAX_ENTRIES];
static struct device_entry devices[MAX_ENTRIES];
static uint64_t last_present_ns;
static int queue_id = -2;

static void *dispatch_key(const void *object) { return *(void **)object; }

static uint64_t now_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec;
}

static struct instance_entry *find_instance(void *key) {
    for (int i = 0; i < MAX_ENTRIES; i++)
        if (instances[i].key == key) return &instances[i];
    return NULL;
}

static struct device_entry *find_device(void *key) {
    for (int i = 0; i < MAX_ENTRIES; i++)
        if (devices[i].key == key) return &devices[i];
    return NULL;
}

static void record_frame(void) {
    uint64_t now = now_ns();
    pthread_mutex_lock(&lock);
    uint64_t prev = last_present_ns;
    last_present_ns = now;
    if (queue_id == -2) queue_id = msgget(FREAM_VKFPS_KEY, IPC_CREAT | 0666);
    int qid = queue_id;
    pthread_mutex_unlock(&lock);
    if (prev == 0 || qid < 0) return;
    struct frame_msg msg = {1, 1, (uint32_t)getpid(), now - prev};
    msgsnd(qid, &msg, sizeof(msg) - sizeof(long), IPC_NOWAIT);
}

static VkResult VKAPI_CALL fream_QueuePresentKHR(VkQueue queue, const VkPresentInfoKHR *info) {
    pthread_mutex_lock(&lock);
    struct device_entry *d = find_device(dispatch_key(queue));
    PFN_vkQueuePresentKHR next = d ? d->present : NULL;
    pthread_mutex_unlock(&lock);
    if (!next) return VK_ERROR_DEVICE_LOST;
    record_frame();
    return next(queue, info);
}

static VkResult VKAPI_CALL fream_CreateInstance(const VkInstanceCreateInfo *ci, const VkAllocationCallbacks *alloc,
                                                VkInstance *instance) {
    VkLayerInstanceCreateInfo *chain = (VkLayerInstanceCreateInfo *)ci->pNext;
    while (chain && !(chain->sType == VK_STRUCTURE_TYPE_LOADER_INSTANCE_CREATE_INFO && chain->function == VK_LAYER_LINK_INFO))
        chain = (VkLayerInstanceCreateInfo *)chain->pNext;
    if (!chain) return VK_ERROR_INITIALIZATION_FAILED;
    PFN_vkGetInstanceProcAddr gipa = chain->u.pLayerInfo->pfnNextGetInstanceProcAddr;
    chain->u.pLayerInfo = chain->u.pLayerInfo->pNext;
    PFN_vkCreateInstance create = (PFN_vkCreateInstance)gipa(VK_NULL_HANDLE, "vkCreateInstance");
    if (!create) return VK_ERROR_INITIALIZATION_FAILED;
    VkResult r = create(ci, alloc, instance);
    if (r != VK_SUCCESS) return r;
    pthread_mutex_lock(&lock);
    struct instance_entry *slot = find_instance(NULL);
    if (slot) {
        slot->key = dispatch_key(*instance);
        slot->gipa = gipa;
        slot->destroy = (PFN_vkDestroyInstance)gipa(*instance, "vkDestroyInstance");
    }
    pthread_mutex_unlock(&lock);
    return r;
}

static void VKAPI_CALL fream_DestroyInstance(VkInstance instance, const VkAllocationCallbacks *alloc) {
    pthread_mutex_lock(&lock);
    struct instance_entry *e = find_instance(dispatch_key(instance));
    PFN_vkDestroyInstance next = e ? e->destroy : NULL;
    if (e) memset(e, 0, sizeof(*e));
    pthread_mutex_unlock(&lock);
    if (next) next(instance, alloc);
}

static VkResult VKAPI_CALL fream_CreateDevice(VkPhysicalDevice physical, const VkDeviceCreateInfo *ci,
                                              const VkAllocationCallbacks *alloc, VkDevice *device) {
    VkLayerDeviceCreateInfo *chain = (VkLayerDeviceCreateInfo *)ci->pNext;
    while (chain && !(chain->sType == VK_STRUCTURE_TYPE_LOADER_DEVICE_CREATE_INFO && chain->function == VK_LAYER_LINK_INFO))
        chain = (VkLayerDeviceCreateInfo *)chain->pNext;
    if (!chain) return VK_ERROR_INITIALIZATION_FAILED;
    PFN_vkGetInstanceProcAddr gipa = chain->u.pLayerInfo->pfnNextGetInstanceProcAddr;
    PFN_vkGetDeviceProcAddr gdpa = chain->u.pLayerInfo->pfnNextGetDeviceProcAddr;
    chain->u.pLayerInfo = chain->u.pLayerInfo->pNext;
    PFN_vkCreateDevice create = (PFN_vkCreateDevice)gipa(VK_NULL_HANDLE, "vkCreateDevice");
    if (!create) return VK_ERROR_INITIALIZATION_FAILED;
    VkResult r = create(physical, ci, alloc, device);
    if (r != VK_SUCCESS) return r;
    pthread_mutex_lock(&lock);
    struct device_entry *slot = find_device(NULL);
    if (slot) {
        slot->key = dispatch_key(*device);
        slot->gdpa = gdpa;
        slot->destroy = (PFN_vkDestroyDevice)gdpa(*device, "vkDestroyDevice");
        slot->present = (PFN_vkQueuePresentKHR)gdpa(*device, "vkQueuePresentKHR");
    }
    pthread_mutex_unlock(&lock);
    return r;
}

static void VKAPI_CALL fream_DestroyDevice(VkDevice device, const VkAllocationCallbacks *alloc) {
    pthread_mutex_lock(&lock);
    struct device_entry *e = find_device(dispatch_key(device));
    PFN_vkDestroyDevice next = e ? e->destroy : NULL;
    if (e) memset(e, 0, sizeof(*e));
    pthread_mutex_unlock(&lock);
    if (next) next(device, alloc);
}

EXPORT VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL fream_GetDeviceProcAddr(VkDevice device, const char *name);

EXPORT VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL fream_GetInstanceProcAddr(VkInstance instance, const char *name) {
    if (!strcmp(name, "vkGetInstanceProcAddr")) return (PFN_vkVoidFunction)fream_GetInstanceProcAddr;
    if (!strcmp(name, "vkGetDeviceProcAddr")) return (PFN_vkVoidFunction)fream_GetDeviceProcAddr;
    if (!strcmp(name, "vkCreateInstance")) return (PFN_vkVoidFunction)fream_CreateInstance;
    if (!strcmp(name, "vkDestroyInstance")) return (PFN_vkVoidFunction)fream_DestroyInstance;
    if (!strcmp(name, "vkCreateDevice")) return (PFN_vkVoidFunction)fream_CreateDevice;
    if (!strcmp(name, "vkDestroyDevice")) return (PFN_vkVoidFunction)fream_DestroyDevice;
    if (!strcmp(name, "vkQueuePresentKHR")) return (PFN_vkVoidFunction)fream_QueuePresentKHR;
    if (!instance) return NULL;
    pthread_mutex_lock(&lock);
    struct instance_entry *e = find_instance(dispatch_key(instance));
    PFN_vkGetInstanceProcAddr next = e ? e->gipa : NULL;
    pthread_mutex_unlock(&lock);
    return next ? next(instance, name) : NULL;
}

EXPORT VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL fream_GetDeviceProcAddr(VkDevice device, const char *name) {
    if (!strcmp(name, "vkGetDeviceProcAddr")) return (PFN_vkVoidFunction)fream_GetDeviceProcAddr;
    if (!strcmp(name, "vkDestroyDevice")) return (PFN_vkVoidFunction)fream_DestroyDevice;
    if (!strcmp(name, "vkQueuePresentKHR")) return (PFN_vkVoidFunction)fream_QueuePresentKHR;
    if (!device) return NULL;
    pthread_mutex_lock(&lock);
    struct device_entry *e = find_device(dispatch_key(device));
    PFN_vkGetDeviceProcAddr next = e ? e->gdpa : NULL;
    pthread_mutex_unlock(&lock);
    return next ? next(device, name) : NULL;
}
