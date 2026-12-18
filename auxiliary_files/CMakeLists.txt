# Copyright 2022-2023 The Mumble Developers. See LICENSE.
# Leave live configuration alone on upgrade. ops/install.sh provisions it once.
install(FILES "${CMAKE_SOURCE_DIR}/LICENSE" "${CMAKE_SOURCE_DIR}/README.md"
        DESTINATION "${CMAKE_INSTALL_DOCDIR}")
install(FILES "${CMAKE_SOURCE_DIR}/ops/rble.ini" "${CMAKE_SOURCE_DIR}/ops/rble.service"
              "${CMAKE_SOURCE_DIR}/ops/rble.sysusers"
        DESTINATION "${CMAKE_INSTALL_DATADIR}/rble")
if(ice)
    install(FILES "${CMAKE_SOURCE_DIR}/src/murmur/MumbleServer.ice"
            DESTINATION "${CMAKE_INSTALL_DATADIR}/rble")
endif()
