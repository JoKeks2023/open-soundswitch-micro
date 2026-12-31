#include "SerialPort.h"
#include "SerialCable.h"

#include <DriverKit/IOLib.h>
#include <DriverKit/IOBufferMemoryDescriptor.h>
#include <DriverKit/IODispatchQueue.h>
#include <DriverKit/IOMemoryMap.h>
#include <DriverKit/OSDictionary.h>
#include <DriverKit/OSNumber.h>
#include <SerialDriverKit/SerialDriverKit.h>
#include <SerialDriverKit/SerialPortInterface.h>

/// A ring buffer shared with the kernel. The positions count up forever; the size is a power of two.
struct Ring {
    uint8_t *bytes;
    uint32_t size;
};

struct SerialPort_IVars {
    SerialCable *cable;
    uint32_t end;
    bool open;
    bool otherEndOpen;
    IOMemoryMap *maps[3];
    driverkit::serial::SerialPortInterface *shared;
    Ring rx;
    Ring tx;
};

bool SerialPort::init() {
    if (!super::init()) return false;
    ivars = IONewZero(SerialPort_IVars, 1);
    return ivars != nullptr;
}

void SerialPort::free() {
    if (ivars != nullptr) Unmap();
    IOSafeDeleteNULL(ivars, SerialPort_IVars, 1);
    super::free();
}

kern_return_t IMPL(SerialPort, Start) {
    kern_return_t result = Start(provider, SUPERDISPATCH);
    if (result != kIOReturnSuccess) return result;

    SerialCable *cable = OSDynamicCast(SerialCable, provider);
    OSDictionary *properties = nullptr;
    if (cable == nullptr || CopyProperties(&properties) != kIOReturnSuccess) return kIOReturnBadArgument;
    OSNumber *end = OSDynamicCast(OSNumber, properties->getObject("CableEnd"));
    const uint32_t number = end != nullptr ? end->unsigned32BitValue() : 2;
    OSSafeReleaseNULL(properties);
    if (number > 1) return kIOReturnBadArgument;

    // Both ends and the cable share one queue, so nothing here needs a lock.
    IODispatchQueue *queue = nullptr;
    result = cable->CopyDispatchQueue(kIOServiceDefaultQueueName, &queue);
    if (result == kIOReturnSuccess) result = SetDispatchQueue(kIOServiceDefaultQueueName, queue);
    OSSafeReleaseNULL(queue);
    if (result != kIOReturnSuccess) return result;

    ivars->cable = cable;
    ivars->end = number;
    cable->Attach(this, number);
    return RegisterService();
}

kern_return_t IMPL(SerialPort, Stop) {
    if (ivars->cable != nullptr) {
        ivars->cable->SetOpen(ivars->end, false);
        ivars->cable->Detach(ivars->end);
        ivars->cable = nullptr;
    }
    ivars->open = false;
    Unmap();
    return Stop(provider, SUPERDISPATCH);
}

// MARK: Buffers

/// The system calls this each time a program opens the port.
kern_return_t IMPL(SerialPort, ConnectQueues) {
    Unmap();
    kern_return_t result = ConnectQueues(ifmd, rxqmd, txqmd, in_rxqmd, in_txqmd, in_rxqoffset,
                                         in_txqoffset, in_rxqlogsz, in_txqlogsz, SUPERDISPATCH);
    if (result != kIOReturnSuccess) return result;

    IOMemoryDescriptor *const memory[3] = {*ifmd, *rxqmd, *txqmd};
    for (int i = 0; i < 3; i++) {
        result = memory[i] != nullptr ? memory[i]->CreateMapping(0, 0, 0, 0, 0, &ivars->maps[i])
                                      : kIOReturnNoMemory;
        if (result != kIOReturnSuccess) {
            Unmap();
            return result;
        }
    }
    auto *shared = reinterpret_cast<driverkit::serial::SerialPortInterface *>(ivars->maps[0]->GetAddress());
    const auto ring = [](IOMemoryMap *map, uint32_t offset, uint8_t logSize) -> Ring {
        if (logSize == 0 || logSize > driverkit::serial::kSerialQueueLogSizeMax) return {};
        const uint32_t size = 1u << logSize;
        if (uint64_t(offset) + size > map->GetLength()) return {};
        return {reinterpret_cast<uint8_t *>(map->GetAddress()) + offset, size};
    };
    if (ivars->maps[0]->GetLength() >= sizeof(*shared)) {
        ivars->rx = ring(ivars->maps[1], shared->rxqoffset, shared->rxqlogsz);
        ivars->tx = ring(ivars->maps[2], shared->txqoffset, shared->txqlogsz);
    }
    if (ivars->rx.size == 0 || ivars->tx.size == 0) {
        Unmap();
        return kIOReturnBadArgument;
    }
    ivars->shared = shared;
    return kIOReturnSuccess;
}

kern_return_t IMPL(SerialPort, DisconnectQueues) {
    Unmap();
    return DisconnectQueues(SUPERDISPATCH);
}

void SerialPort::Unmap() {
    ivars->shared = nullptr;
    ivars->rx = {};
    ivars->tx = {};
    for (IOMemoryMap *&map : ivars->maps) OSSafeReleaseNULL(map);
}

// MARK: Data

void IMPL(SerialPort, TxDataAvailable) {
    if (ivars->cable != nullptr) ivars->cable->Move(ivars->end);
}

void IMPL(SerialPort, RxFreeSpaceAvailable) {
    if (ivars->cable != nullptr) ivars->cable->Move(1 - ivars->end);
}

void SerialPort::SendTo(SerialPort *other) {
    if (ivars->shared == nullptr) return;
    const uint32_t end = __atomic_load_n(&ivars->shared->txPI, __ATOMIC_ACQUIRE);
    uint32_t from = __atomic_load_n(&ivars->shared->txCI, __ATOMIC_RELAXED);
    uint32_t count = end - from;
    if (count == 0 || count > ivars->tx.size) return;

    if (other != nullptr && other->ivars->open && other->ivars->shared != nullptr) {
        auto *target = other->ivars->shared;
        const Ring &rx = other->ivars->rx;
        uint32_t to = __atomic_load_n(&target->rxPI, __ATOMIC_RELAXED);
        const uint32_t used = to - __atomic_load_n(&target->rxCI, __ATOMIC_ACQUIRE);
        // The rest follows with RxFreeSpaceAvailable.
        const uint32_t space = used < rx.size ? rx.size - 1 - used : 0;
        if (count > space) count = space;
        if (count == 0) return;
        for (uint32_t i = 0; i < count; i++) {
            rx.bytes[(to + i) & (rx.size - 1)] = ivars->tx.bytes[(from + i) & (ivars->tx.size - 1)];
        }
        __atomic_store_n(&target->rxPI, to + count, __ATOMIC_RELEASE);
        other->RxDataAvailable();
    }
    __atomic_store_n(&ivars->shared->txCI, from + count, __ATOMIC_RELEASE);
    TxFreeSpaceAvailable();
}

// MARK: Line state

kern_return_t IMPL(SerialPort, HwActivate) {
    ivars->open = true;
    if (ivars->cable != nullptr) {
        ivars->cable->SetOpen(ivars->end, true);
        ivars->cable->Move(1 - ivars->end);
    }
    return kIOReturnSuccess;
}

kern_return_t IMPL(SerialPort, HwDeactivate) {
    ivars->open = false;
    if (ivars->cable != nullptr) {
        ivars->cable->SetOpen(ivars->end, false);
        // Nobody reads any more; do not leave the other program waiting for space.
        ivars->cable->Move(1 - ivars->end);
    }
    return kIOReturnSuccess;
}

void SerialPort::SetOtherEndOpen(bool open) {
    ivars->otherEndOpen = open;
    if (ivars->open) SetModemStatus(true, open, false, open);
}

kern_return_t IMPL(SerialPort, HwGetModemStatus) {
    *cts = true;
    *dsr = ivars->otherEndOpen;
    *ri = false;
    *dcd = ivars->otherEndOpen;
    return kIOReturnSuccess;
}

// Speed and format do not matter without a wire.
kern_return_t IMPL(SerialPort, HwResetFIFO) { return kIOReturnSuccess; }
kern_return_t IMPL(SerialPort, HwSendBreak) { return kIOReturnSuccess; }
kern_return_t IMPL(SerialPort, HwProgramUART) { return kIOReturnSuccess; }
kern_return_t IMPL(SerialPort, HwProgramBaudRate) { return kIOReturnSuccess; }
kern_return_t IMPL(SerialPort, HwProgramMCR) { return kIOReturnSuccess; }
kern_return_t IMPL(SerialPort, HwProgramLatencyTimer) { return kIOReturnSuccess; }
kern_return_t IMPL(SerialPort, HwProgramFlowControl) { return kIOReturnSuccess; }
