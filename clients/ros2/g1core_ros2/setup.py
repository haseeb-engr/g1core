from setuptools import setup

setup(
    name="g1core_ros2",
    version="0.1.0",
    packages=["g1core_ros2"],
    data_files=[
        ("share/ament_index/resource_index/packages", ["resource/g1core_ros2"]),
        ("share/g1core_ros2", ["package.xml"]),
    ],
    install_requires=["setuptools"],
    license="Apache-2.0",
    entry_points={"console_scripts": ["bridge = g1core_ros2.bridge:main"]},
)
