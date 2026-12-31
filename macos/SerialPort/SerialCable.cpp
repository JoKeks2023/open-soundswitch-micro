#include "SerialCable.h"
#include "SerialPort.h"

#include <DriverKit/IOLib.h>
#include <DriverKit/IODispatchQueue.h>

struct SerialCable_IVars {
    SerialPort *ends[2];
};

static const char *const kEndProperties[2] = {"SoftwareEndProperties", "DriverEndProperties"};

bool SerialCable::init() {
    if (!super::init()) return false;
    ivars = IONewZero(SerialCable_IVars, 1);
    return ivars != nullptr;
}

void SerialCable::free() {
    IOSafeDeleteNULL(ivars, SerialCable_IVars, 1);
    super::free();
}

kern_return_t IMPL(SerialCable, Start) {
    kern_return_t result = Start(provider, SUPERDISPATCH);
    if (result != kIOReturnSuccess) return result;
    for (const char *properties : kEndProperties) {
        IOService *service = nullptr;
        result = Create(this, properties, &service);
        if (result != kIOReturnSuccess) {
            os_log(OS_LOG_DEFAULT, "Micro DMX: creating %{public}s failed: 0x%x", properties, result);
            Stop(provider, SUPERDISPATCH);
            return result;
        }
        // The system keeps the service; it reports itself through Attach.
        OSSafeReleaseNULL(service);
    }
    return RegisterService();
}

kern_return_t IMPL(SerialCable, Stop) {
    return Stop(provider, SUPERDISPATCH);
}

void SerialCable::Attach(SerialPort *port, uint32_t end) { ivars->ends[end] = port; }

void SerialCable::Detach(uint32_t end) { ivars->ends[end] = nullptr; }

void SerialCable::Move(uint32_t from) {
    if (SerialPort *sender = ivars->ends[from]) sender->SendTo(ivars->ends[1 - from]);
}

void SerialCable::SetOpen(uint32_t end, bool open) {
    if (SerialPort *other = ivars->ends[1 - end]) other->SetOtherEndOpen(open);
}
